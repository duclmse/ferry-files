//! The text as a whole: what's saved of it, all of it replaced, and leaving it.

use super::*;

impl Editor {
    /// Whether there are changes not saved.
    pub fn is_dirty(&self) -> bool {
        // Undoing back to the text saved makes it so again.
        self.history.state() != self.saved_at
    }

    /// The text to save: with the line endings it came with, and its byte order mark if it had
    /// one.
    pub fn saved_text(&self) -> String {
        let text = self.lines.join(self.eol.as_str());
        if self.bom {
            format!("\u{feff}{text}")
        } else {
            text
        }
    }

    /// Ends the undo step, so what's typed from here is a step of its own, and gives this
    /// state of the text, for `mark_saved`.
    pub fn seal(&mut self) -> u64 {
        self.history.seal();
        self.history.state()
    }

    /// The text as it was at `state` (from `seal`) is saved, with one kind of line ending now.
    pub fn mark_saved(&mut self, state: u64, cx: &mut Context<Self>) {
        self.saved_at = state;
        self.mixed = false;
        cx.notify();
    }

    /// Says something about the text, as a notification; words ending in "…" (work going on)
    /// stay in the status bar till the next.
    pub fn tell(&mut self, words: impl Into<String>, bad: bool, cx: &mut Context<Self>) {
        self.note = Some((words.into(), bad));
        cx.notify();
    }

    /// The text's new name, which says its language unless one was picked.
    pub fn rename(&mut self, name: String, cx: &mut Context<Self>) {
        if name != self.name {
            self.name = name;
            self.set_language(self.lang, cx);
        }
    }

    /// Puts `text` in place of all of it, as one change not saved yet: Undo brings back what
    /// was here. The line endings and byte order mark stay this text's.
    pub fn put_text(&mut self, text: String, cx: &mut Context<Self>) {
        let (text, _) = without_bom(text);
        self.put_lines(to_lf(text).0, cx);
        self.history.seal();
    }

    /// Puts `text` in place of all of it, as it's saved now: with its line endings and byte
    /// order mark. Undo brings back what was here.
    pub fn load_text(&mut self, text: String, cx: &mut Context<Self>) {
        let (text, bom) = without_bom(text);
        let (text, eol, mixed) = to_lf(text);
        self.put_lines(text, cx);
        self.saved_at = self.seal();
        (self.bom, self.eol, self.mixed) = (bom, eol, mixed);
    }

    /// `load_text`, for the same bytes read in another encoding: with nothing to undo, as the
    /// text before would be saved as other bytes in this one.
    pub fn load_as(
        &mut self,
        text: String,
        encoding: ferry_core::encoding::Encoding,
        cx: &mut Context<Self>,
    ) {
        self.load_text(text, cx);
        self.encoding = encoding;
        self.history = Default::default();
        self.saved_at = self.history.state();
    }

    fn put_lines(&mut self, text: String, cx: &mut Context<Self>) {
        self.anchor = None;
        self.before_edit(0, self.lines.len() - 1, history::Kind::Other);
        self.lines = text.split('\n').map(str::to_string).collect();
        self.cursor = text::clamp_pos(&self.lines, self.cursor);
        self.after_edit(cx);
    }

    /// Escape: closes the find widget, else the editor.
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
            self.focus(window, cx);
            cx.notify();
            return;
        }
        // A box in a form stays with its form: there's nothing to leave.
        if !self.bare {
            self.leave(cx);
        }
    }

    /// Done with the text (`EditorEvent::Closed`); with changes not saved, once asked in the
    /// ask dialog.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if !self.is_dirty() {
            cx.emit(EditorEvent::Closed);
            return;
        }
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            format!("Close “{}” without saving?", self.name),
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
