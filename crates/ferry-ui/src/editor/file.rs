//! Saving and closing.

use super::*;

impl Editor {
    /// Writes the text back through `Device::write`, which refuses when the file changed on the
    /// device since it was opened (or saved), and backs up what it replaces.
    pub(super) fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        self.write(true, cx);
    }

    /// Saves; without `check`, over a file that changed on the device since (its old contents
    /// are backed up as on any save).
    pub(super) fn write(&mut self, check: bool, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if let Some(f) = &self.save_to {
            match f(&self.saved_text()) {
                Ok(()) => {
                    self.mark_saved();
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
        self.conflict = false;
        self.note = Some(("Saving…".into(), false));
        // Typing during the save is a step of its own, so the state saved is known.
        self.history.seal();
        let state = self.history.state();
        cx.notify();
        let (dev, path, text, version) = (
            self.dev.clone(),
            self.path.clone(),
            self.saved_text(),
            self.version.clone(),
        );
        // Kept in the file's local history too, once written.
        let history = self
            .history_of()
            .filter(|_| crate::settings::prefs(cx).local_history);
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let base = check.then_some(version.as_str());
                    let done = dev.write(&path, text.as_bytes(), base, false);
                    if let (Ok(_), Some(r)) = (&done, history) {
                        let limits = ferry_core::local_history::Limits::default();
                        if let Err(e) =
                            ferry_core::local_history::record(&r, text.as_bytes(), "Saved", limits)
                        {
                            eprintln!("Couldn't keep {path} in the local history: {e}");
                        }
                    }
                    done
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match done {
                    Ok(w) => {
                        this.version = w.version;
                        this.saved_at = state;
                        // Saved with one kind of line ending now.
                        this.mixed = false;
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
                        this.conflict = true;
                        this.note = Some((
                            format!("{m} Overwrite it with this text, or reload to see theirs."),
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

    /// Where the file's local history is kept: None for text not saved to a file of its own (a
    /// book's chapter, a text box).
    pub fn history_of(&self) -> Option<ferry_core::local_history::Resource> {
        (self.save_to.is_none() && !self.bare).then(|| {
            ferry_core::local_history::Resource::new(
                &self.dev.place(),
                self.dev.ident(),
                &self.path,
            )
        })
    }

    /// The text as it is now, saved or not, its lines ending in LF.
    pub fn text_now(&self) -> String {
        self.text()
    }

    /// Puts back `text`, a save from the local history (from `when`), as one change: Undo
    /// brings back what was here, and it's written only when saved.
    pub fn put_back(&mut self, text: String, when: &str, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let text = text
            .strip_prefix('\u{feff}')
            .map(str::to_string)
            .unwrap_or(text);
        let (text, _, _) = to_lf(text);
        self.anchor = None;
        self.before_edit(0, self.lines.len() - 1, history::Kind::Other);
        self.lines = text.split('\n').map(str::to_string).collect();
        self.cursor = text::clamp_pos(&self.lines, self.cursor);
        self.after_edit(cx);
        self.history.seal();
        self.note = Some((
            format!(
                "Put back the save from {when}. Save to keep it; Undo brings back what was here."
            ),
            false,
        ));
        cx.notify();
    }

    /// After a conflict: reads the file again as it is on the device, leaving the changes made
    /// here (Undo brings them back).
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.note = Some(("Reloading…".into(), false));
        cx.notify();
        let (dev, path) = (self.dev.clone(), self.path.clone());
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { Self::read(&dev, &path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match read {
                    Ok((text, version)) => {
                        let (text, bom) = match text.strip_prefix('\u{feff}') {
                            Some(t) => (t.to_string(), true),
                            None => (text, false),
                        };
                        let (text, eol, mixed) = to_lf(text);
                        (this.bom, this.eol, this.mixed, this.version) = (bom, eol, mixed, version);
                        this.conflict = false;
                        this.anchor = None;
                        this.before_edit(0, this.lines.len() - 1, history::Kind::Other);
                        this.lines = text.split('\n').map(str::to_string).collect();
                        this.cursor = text::clamp_pos(&this.lines, this.cursor);
                        this.after_edit(cx);
                        this.mark_saved();
                        this.note = Some((
                            "Reloaded. Undo brings back the changes made here.".into(),
                            false,
                        ));
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn close(&mut self, _: &Close, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            let room = self.room_top();
            self.find = None;
            self.keep_place(room);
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

    /// Back to the folder; with changes not saved, once asked in the ask dialog.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if !self.dirty() {
            cx.emit(EditorEvent::Closed);
            return;
        }
        let name = ferry_core::device::basename(&self.path).to_string();
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            format!("Close “{name}” without saving?"),
            "The changes made since it was last saved are lost.",
            "Close without saving",
            move |_, cx| {
                let _ = me.update(cx, |_, cx| cx.emit(EditorEvent::Closed));
            },
        )
        .danger()
        .show(cx);
    }
}
