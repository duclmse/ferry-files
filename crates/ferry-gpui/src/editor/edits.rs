//! Typing, deleting, the clipboard, undo and redo.

use super::history::{bytes_of, Kind, Splice};
use super::text::{clamp_pos, shift_colours, shift_lines, shift_pos};
use super::*;

impl Editor {
    /// Remembers the lines `lo..=hi` for Undo, before a change that stays among them.
    pub(super) fn before_edit(&mut self, lo: usize, hi: usize, kind: Kind) {
        self.history.begin(&self.lines, lo, hi, self.cursor, kind);
    }

    /// The lines the selection covers, or the cursor's line.
    pub(super) fn span(&self) -> (usize, usize) {
        match self.selection() {
            Some(((l0, _), (l1, _))) => (l0, l1),
            None => (self.cursor.0, self.cursor.0),
        }
    }

    pub(super) fn after_edit(&mut self, cx: &mut Context<Self>) {
        // Without a step begun, the size is counted again.
        if self.history.is_pending() {
            if let Some(sp) = self.history.finish(&self.lines, self.cursor) {
                self.spliced(sp);
            }
        } else {
            self.size = bytes_of(&self.lines);
            self.colours.clear();
        }
        self.dirty = true;
        self.leaving = false;
        self.edits += 1;
        self.anchor = None;
        self.marked = None;
        self.reveal();
        if self.find.is_some() {
            // The text changed: a jump to a match asked for was for the old text.
            self.want_hit = None;
            self.find_soon(cx);
        }
        self.recolour(cx);
        cx.notify();
    }

    /// Keeps the size and the colours in step with an edit that replaced lines.
    fn spliced(&mut self, sp: Splice) {
        self.size = (self.size + sp.new_bytes).saturating_sub(sp.old_bytes);
        shift_colours(&mut self.colours, sp.start, sp.removed, sp.added);
    }

    /// Takes out the selection, leaving the cursor where it was.
    pub(super) fn delete_selection(&mut self) -> bool {
        let Some(((l0, b0), (l1, b1))) = self.selection() else {
            return false;
        };
        let tail = self.lines[l1][b1..].to_string();
        self.lines[l0].truncate(b0);
        self.lines[l0].push_str(&tail);
        self.lines.drain(l0 + 1..=l1);
        self.cursor = (l0, b0);
        self.anchor = None;
        true
    }

    /// Puts `text` in at the cursor, over the selection.
    pub(super) fn insert(&mut self, text: &str) {
        self.delete_selection();
        let (l, b) = self.cursor;
        let tail = self.lines[l].split_off(b);
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        self.lines[l].push_str(first);
        let mut at = l;
        for p in parts {
            at += 1;
            self.lines.insert(at, p.to_string());
        }
        let end = self.lines[at].len();
        self.lines[at].push_str(&tail);
        self.cursor = (at, end);
    }

    pub(super) fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let (lo, hi) = self.span();
        // One letter typed with nothing selected joins the typing before it in one undo step.
        let typing = self.selection().is_none()
            && text.chars().count() == 1
            && !text.contains(char::is_whitespace);
        self.before_edit(lo, hi, if typing { Kind::Typing } else { Kind::Other });
        self.insert(&text);
        self.after_edit(cx);
    }

    pub(super) fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let (lo, hi) = if self.selection().is_some() {
            self.span()
        } else {
            let from = self.prev_char(self.cursor);
            if from == self.cursor {
                return;
            }
            (from.0, self.cursor.0)
        };
        self.before_edit(lo, hi, Kind::Other);
        if !self.delete_selection() {
            self.anchor = Some(self.prev_char(self.cursor));
            self.delete_selection();
        }
        self.after_edit(cx);
    }

    pub(super) fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let (lo, hi) = if self.selection().is_some() {
            self.span()
        } else {
            let to = self.next_char(self.cursor);
            if to == self.cursor {
                return;
            }
            (self.cursor.0, to.0)
        };
        self.before_edit(lo, hi, Kind::Other);
        if !self.delete_selection() {
            self.anchor = Some(self.next_char(self.cursor));
            self.delete_selection();
        }
        self.after_edit(cx);
    }

    /// A new line, indented as the one it's split from.
    pub(super) fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        let line = &self.lines[self.cursor.0];
        let indent: String = line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        self.type_text(&format!("\n{indent}"), cx);
    }

    /// Tab: spaces at the cursor, or every selected line indented.
    pub(super) fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection().is_some() {
            self.shift_selected(false, cx);
        } else {
            self.type_text(&" ".repeat(TAB), cx);
        }
    }

    /// Shift-Tab: a step of indent off the cursor's line or every selected line.
    pub(super) fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        self.shift_selected(true, cx);
    }

    /// Indents or outdents the lines the selection touches as one undo step, keeping it selected.
    fn shift_selected(&mut self, out: bool, cx: &mut Context<Self>) {
        let (lo, mut hi) = self.span();
        // A selection that ends at the start of a line doesn't take that line in.
        if let Some(((l0, _), (l1, 0))) = self.selection() {
            if l1 > l0 {
                hi = l1 - 1;
            }
        }
        self.before_edit(lo, hi, Kind::Other);
        let deltas = shift_lines(&mut self.lines, lo, hi, out);
        if deltas.iter().all(|d| *d == 0) {
            self.history.cancel();
            return;
        }
        let anchor = self.anchor.map(|a| shift_pos(a, lo, &deltas));
        self.cursor = shift_pos(self.cursor, lo, &deltas);
        self.after_edit(cx);
        self.anchor = anchor;
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        if self.selection().is_some() {
            self.copy(&Copy, w, cx);
            let (lo, hi) = self.span();
            self.before_edit(lo, hi, Kind::Other);
            self.delete_selection();
            self.after_edit(cx);
        }
    }

    pub(super) fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.type_text(&t, cx);
        }
    }

    pub(super) fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((cur, sp)) = self.history.undo(&mut self.lines) {
            self.spliced(sp);
            self.restored(cur, cx);
        }
    }

    pub(super) fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((cur, sp)) = self.history.redo(&mut self.lines) {
            self.spliced(sp);
            self.restored(cur, cx);
        }
    }

    /// After Undo or Redo changed the lines: the cursor, and what depends on the text.
    fn restored(&mut self, cur: Pos, cx: &mut Context<Self>) {
        self.cursor = clamp_pos(&self.lines, cur);
        self.dirty = true;
        self.edits += 1;
        self.anchor = None;
        self.marked = None;
        self.reveal();
        if self.find.is_some() {
            // The text changed: a jump to a match asked for was for the old text.
            self.want_hit = None;
            self.find_soon(cx);
        }
        self.recolour(cx);
        cx.notify();
    }
}
