//! Typing, deleting, the clipboard, undo and redo.

use super::*;

impl Editor {
    /// Remembers the text for Undo, before a change.
    pub(super) fn before_edit(&mut self) {
        self.undo.push((self.lines.clone(), self.cursor));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub(super) fn after_edit(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.leaving = false;
        self.edits += 1;
        self.anchor = None;
        self.reveal();
        if self.find.is_some() {
            self.find_all(cx);
        }
        self.recolour(cx);
        cx.notify();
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
        self.before_edit();
        self.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
        self.after_edit(cx);
    }

    pub(super) fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.before_edit();
        if !self.delete_selection() {
            let from = self.prev_char(self.cursor);
            if from == self.cursor {
                self.undo.pop();
                return;
            }
            self.anchor = Some(from);
            self.delete_selection();
        }
        self.after_edit(cx);
    }

    pub(super) fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.before_edit();
        if !self.delete_selection() {
            let to = self.next_char(self.cursor);
            if to == self.cursor {
                self.undo.pop();
                return;
            }
            self.anchor = Some(to);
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

    pub(super) fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        self.type_text(&" ".repeat(TAB), cx);
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        if self.selection().is_some() {
            self.copy(&Copy, w, cx);
            self.before_edit();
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
        if let Some((lines, cur)) = self.undo.pop() {
            self.redo
                .push((std::mem::replace(&mut self.lines, lines), self.cursor));
            self.cursor = cur;
            self.dirty = true;
            self.edits += 1;
            self.anchor = None;
            self.reveal();
            self.recolour(cx);
            cx.notify();
        }
    }

    pub(super) fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((lines, cur)) = self.redo.pop() {
            self.undo
                .push((std::mem::replace(&mut self.lines, lines), self.cursor));
            self.cursor = cur;
            self.dirty = true;
            self.edits += 1;
            self.anchor = None;
            self.reveal();
            self.recolour(cx);
            cx.notify();
        }
    }
}
