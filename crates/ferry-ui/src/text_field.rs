//! A one-line text field (a new folder's name, a rename), with the system's text input, so
//! accents and input methods work. GPUI has no text field of its own; this follows the one in
//! GPUI's examples (`examples/input.rs`). Enter and Escape are told to the field's owner
//! (`FieldEvent`).

use crate::icons::Icon;
use crate::theme::theme;
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div,
    fill, point, prelude::*, px, size,
};
use std::ops::Range;

actions!(
    text_field,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToStart,
        DeleteToEnd,
        Paste,
        Cut,
        Copy,
        Submit,
        Cancel
    ]
);

actions!(form, [NextField, PrevField]);

const CONTEXT: &str = "TextField";

/// The key context of a form with more than one field: Tab and Shift-Tab move between them
/// there, instead of to the other pane (see `tab_between`).
const FORM: &str = "Form";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        crate::keys::key("backspace", Backspace, Some(CONTEXT), cx),
        crate::keys::key("delete", Delete, Some(CONTEXT), cx),
        crate::keys::key("left", Left, Some(CONTEXT), cx),
        crate::keys::key("right", Right, Some(CONTEXT), cx),
        crate::keys::key("shift-left", SelectLeft, Some(CONTEXT), cx),
        crate::keys::key("shift-right", SelectRight, Some(CONTEXT), cx),
        crate::keys::key("secondary-a", SelectAll, Some(CONTEXT), cx),
        crate::keys::key("home", Home, Some(CONTEXT), cx),
        crate::keys::key("end", End, Some(CONTEXT), cx),
        crate::keys::key("secondary-v", Paste, Some(CONTEXT), cx),
        crate::keys::key("secondary-c", Copy, Some(CONTEXT), cx),
        crate::keys::key("secondary-x", Cut, Some(CONTEXT), cx),
        crate::keys::key("enter", Submit, Some(CONTEXT), cx),
        crate::keys::key("escape", Cancel, Some(CONTEXT), cx),
        crate::keys::key("tab", NextField, Some(FORM), cx),
        crate::keys::key("shift-tab", PrevField, Some(FORM), cx),
        // Shift held while deleting still deletes a character, where the pane around a field
        // would otherwise take Shift-Delete to delete files.
        crate::keys::key("shift-backspace", Backspace, Some(CONTEXT), cx),
        crate::keys::key("shift-delete", Delete, Some(CONTEXT), cx),
        crate::keys::key("shift-home", SelectHome, Some(CONTEXT), cx),
        crate::keys::key("shift-end", SelectEnd, Some(CONTEXT), cx),
        // By words with Ctrl, as on Windows and Linux (and in the editor on a Mac).
        crate::keys::key("ctrl-left", WordLeft, Some(CONTEXT), cx),
        crate::keys::key("ctrl-right", WordRight, Some(CONTEXT), cx),
        crate::keys::key("shift-ctrl-left", SelectWordLeft, Some(CONTEXT), cx),
        crate::keys::key("shift-ctrl-right", SelectWordRight, Some(CONTEXT), cx),
        crate::keys::key("ctrl-backspace", DeleteWordLeft, Some(CONTEXT), cx),
        crate::keys::key("ctrl-delete", DeleteWordRight, Some(CONTEXT), cx),
    ]);
    // A Mac's: ⌥ by words, ⌘ to the ends (one line, so ⌘↑ and ⌘↓ too), and Ctrl-A, Ctrl-E and
    // Ctrl-K as in every Mac text field.
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        crate::keys::key("alt-left", WordLeft, Some(CONTEXT), cx),
        crate::keys::key("alt-right", WordRight, Some(CONTEXT), cx),
        crate::keys::key("shift-alt-left", SelectWordLeft, Some(CONTEXT), cx),
        crate::keys::key("shift-alt-right", SelectWordRight, Some(CONTEXT), cx),
        crate::keys::key("alt-backspace", DeleteWordLeft, Some(CONTEXT), cx),
        crate::keys::key("alt-delete", DeleteWordRight, Some(CONTEXT), cx),
        crate::keys::key("cmd-left", Home, Some(CONTEXT), cx),
        crate::keys::key("cmd-right", End, Some(CONTEXT), cx),
        crate::keys::key("cmd-up", Home, Some(CONTEXT), cx),
        crate::keys::key("cmd-down", End, Some(CONTEXT), cx),
        crate::keys::key("shift-cmd-left", SelectHome, Some(CONTEXT), cx),
        crate::keys::key("shift-cmd-right", SelectEnd, Some(CONTEXT), cx),
        crate::keys::key("shift-cmd-up", SelectHome, Some(CONTEXT), cx),
        crate::keys::key("shift-cmd-down", SelectEnd, Some(CONTEXT), cx),
        crate::keys::key("cmd-backspace", DeleteToStart, Some(CONTEXT), cx),
        crate::keys::key("cmd-delete", DeleteToEnd, Some(CONTEXT), cx),
        crate::keys::key("ctrl-a", Home, Some(CONTEXT), cx),
        crate::keys::key("ctrl-e", End, Some(CONTEXT), cx),
        crate::keys::key("ctrl-k", DeleteToEnd, Some(CONTEXT), cx),
    ]);
    // Elsewhere Alt does what ⌘ does on a Mac (Ctrl is by words there, above).
    if !cfg!(target_os = "macos") {
        cx.bind_keys([
            crate::keys::key("alt-left", Home, Some(CONTEXT), cx),
            crate::keys::key("alt-right", End, Some(CONTEXT), cx),
            crate::keys::key("alt-up", Home, Some(CONTEXT), cx),
            crate::keys::key("alt-down", End, Some(CONTEXT), cx),
            crate::keys::key("shift-alt-left", SelectHome, Some(CONTEXT), cx),
            crate::keys::key("shift-alt-right", SelectEnd, Some(CONTEXT), cx),
            crate::keys::key("shift-alt-up", SelectHome, Some(CONTEXT), cx),
            crate::keys::key("shift-alt-down", SelectEnd, Some(CONTEXT), cx),
            crate::keys::key("alt-backspace", DeleteToStart, Some(CONTEXT), cx),
            crate::keys::key("alt-delete", DeleteToEnd, Some(CONTEXT), cx),
        ]);
    }
}

/// Makes `el` a form whose `fields` (those shown, in the order shown) Tab and Shift-Tab move
/// between, round from the last to the first. The form's own list is used rather than GPUI's
/// tab stops, which run through the whole window: a dialog's Tab stays in the dialog.
pub fn tab_between<E: InteractiveElement>(el: E, fields: Vec<Entity<TextField>>) -> E {
    let back = fields.clone();
    el.key_context(FORM)
        .on_action(move |_: &NextField, window, cx| step(&fields, false, window, cx))
        .on_action(move |_: &PrevField, window, cx| step(&back, true, window, cx))
}

/// Gives the keyboard to the field after (or before) the one that has it, with its text
/// selected, so typing replaces it.
fn step(fields: &[Entity<TextField>], back: bool, window: &mut Window, cx: &mut App) {
    let n = fields.len();
    if n == 0 {
        return;
    }
    let at = fields
        .iter()
        .position(|f| f.read(cx).focus.is_focused(window));
    let to = match (at, back) {
        (None, false) => 0,
        (None, true) => n - 1,
        (Some(i), false) => (i + 1) % n,
        (Some(i), true) => (i + n - 1) % n,
    };
    let f = &fields[to];
    window.focus(&f.read(cx).focus.clone(), cx);
    f.update(cx, |f, cx| {
        f.selected = 0..f.content.len();
        f.reversed = false;
        cx.notify();
    });
}

pub enum FieldEvent {
    /// The text changed (typed, pasted, deleted).
    Changed(String),
    Submit(String),
    Cancel,
}

pub struct TextField {
    focus: FocusHandle,
    content: String,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    last_line: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// How far the text is scrolled left, so the caret stays in the box.
    scroll_x: Pixels,
    /// A password: shown as dots, with a button at its end to see it.
    masked: bool,
    /// The password is seen, as its button was clicked.
    revealed: bool,
    /// Gives the password saved, when it may be shown, for the button while nothing is typed.
    saved: Option<Saved>,
    /// Shown, muted, while it's empty: an example of what goes in it.
    placeholder: SharedString,
    /// Drawn without its own box, inside one its owner draws (with buttons in it).
    bare: bool,
    /// In a row (a new folder's name, a rename): as tall as what holds it (`in_row`), with no
    /// room above and below its text.
    snug: bool,
    /// The left button went down in the field and is still down: moving selects.
    dragging: bool,
    /// The word a double click selected: dragging on from it goes by words.
    word_drag: Option<Range<usize>>,
}

type Saved = Box<dyn Fn() -> Option<String>>;

/// What a password's characters are shown as.
const DOT: char = '•';

impl EventEmitter<FieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    /// A field holding `text`, with `chosen` (a byte range of it) selected: a rename selects
    /// the name without its extension.
    pub fn new(text: &str, chosen: Range<usize>, cx: &mut Context<Self>) -> Self {
        TextField {
            focus: cx.focus_handle(),
            content: text.to_string(),
            selected: chosen,
            reversed: false,
            marked: None,
            last_line: None,
            last_bounds: None,
            scroll_x: px(0.),
            masked: false,
            revealed: false,
            saved: None,
            placeholder: SharedString::default(),
            bare: false,
            snug: false,
            dragging: false,
            word_drag: None,
        }
    }

    /// Changes what's shown while it's empty.
    pub fn set_hint(&mut self, hint: impl Into<SharedString>) {
        self.placeholder = hint.into();
    }

    #[cfg(test)]
    pub fn hint(&self) -> &str {
        &self.placeholder
    }

    /// Drawn without its own edge and background, for a box its owner draws around it.
    pub fn set_bare(&mut self) {
        self.bare = true;
    }

    /// For a row: as tall as what holds it, which `in_row` makes the row's height less a thin
    /// edge, so the box fits inside the row rather than over its edges.
    pub fn set_in_row(&mut self) {
        self.snug = true;
    }

    /// Whether it has the keyboard.
    pub fn focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// The same, for a password: shown as dots, and not copied out, until its button shows it.
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    /// Where the button gets the password saved, while nothing is typed. None: it can't be shown.
    pub fn set_saved(&mut self, saved: Option<Saved>) {
        self.saved = saved;
    }

    /// Whether the text is drawn as dots.
    fn dotted(&self) -> bool {
        self.masked && !self.revealed
    }

    /// Shows the password, the one saved when nothing is typed, or hides it again.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        self.revealed = !self.revealed;
        if self.revealed && self.content.is_empty() {
            match self.saved.as_ref().and_then(|s| s()) {
                Some(p) => self.set_text(&p, cx),
                None => self.revealed = false,
            }
        }
        cx.notify();
    }

    /// The button at a password's end.
    fn eye(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let on = !self.content.is_empty() || self.saved.is_some();
        let tip = match (on, self.revealed) {
            (false, _) => "Shows what you type here",
            (true, true) => "Hide it",
            (true, false) => "Show it",
        };
        div()
            .id("reveal")
            .role(gpui::Role::Button)
            .aria_label(tip)
            .flex_none()
            .ml_1()
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(crate::theme::size::r4())
            .cursor(gpui::CursorStyle::Arrow)
            .child(crate::widgets::sized_icon(
                if self.revealed && on {
                    Icon::EyeOff
                } else {
                    Icon::Eye
                },
                16.,
                t.muted,
            ))
            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
            // Not a press in the text: the caret stays where it is.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation()
            })
            .when(!on, |d| d.opacity(0.4))
            .when(on, |d| {
                d.hover(|s| s.bg(t.hover_strong))
                    .on_click(cx.listener(|this, _, _, cx| this.reveal(cx)))
            })
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Puts `text` in it, with the caret at its end.
    /// The part of the text selected, if any.
    pub fn selected_text(&self) -> Option<&str> {
        self.content
            .get(self.selected.clone())
            .filter(|s| !s.is_empty())
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = text.to_string();
        self.selected = text.len()..text.len();
        self.marked = None;
        cx.notify();
    }

    /// The text as drawn: dots for a password.
    fn shown(&self) -> String {
        if self.dotted() {
            self.content.chars().map(|_| DOT).collect()
        } else {
            self.content.clone()
        }
    }

    /// Where byte `at` of the text is in what's drawn.
    fn to_shown(&self, at: usize) -> usize {
        if self.dotted() {
            self.content[..at.min(self.content.len())].chars().count() * DOT.len_utf8()
        } else {
            at
        }
    }

    /// Where byte `at` of what's drawn is in the text.
    fn text_at(&self, at: usize) -> usize {
        if !self.dotted() {
            return at;
        }
        let n = at / DOT.len_utf8();
        self.content
            .char_indices()
            .nth(n)
            .map_or(self.content.len(), |(i, _)| i)
    }

    fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    fn prev(&self, at: usize) -> usize {
        self.content[..at]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next(&self, at: usize) -> usize {
        self.content[at..]
            .chars()
            .next()
            .map_or(self.content.len(), |c| at + c.len_utf8())
    }

    fn move_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.selected = at..at;
        self.reversed = false;
        cx.notify();
    }

    fn select_to(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.reversed {
            self.selected.start = at;
        } else {
            self.selected.end = at;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
        cx.notify();
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let at = if self.selected.is_empty() {
            self.prev(self.cursor())
        } else {
            self.selected.start
        };
        self.move_to(at, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let at = if self.selected.is_empty() {
            self.next(self.cursor())
        } else {
            self.selected.end
        };
        self.move_to(at, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.prev(self.cursor()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next(self.cursor()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.choose_all(cx);
    }

    /// Selects all its text, so what's typed next replaces it.
    pub fn choose_all(&mut self, cx: &mut Context<Self>) {
        self.selected = 0..self.content.len();
        self.reversed = false;
        cx.notify();
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), cx);
    }

    /// Where a move by words from `at` stops: past any spaces and signs, then past the word's
    /// letters and digits. A password's words aren't shown, so it goes to the end.
    fn word_edge(&self, at: usize, forward: bool) -> usize {
        if self.dotted() {
            return if forward { self.content.len() } else { 0 };
        }
        word_edge(&self.content, at, forward)
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.word_edge(self.cursor(), false);
        self.move_to(at, cx);
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.word_edge(self.cursor(), true);
        self.move_to(at, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.word_edge(self.cursor(), false), cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.word_edge(self.cursor(), true), cx);
    }

    /// Deletes the selection, or else from the caret to `to`.
    fn delete_to(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            self.select_to(to, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to(self.word_edge(self.cursor(), false), window, cx);
    }

    fn delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to(self.word_edge(self.cursor(), true), window, cx);
    }

    fn delete_to_start(&mut self, _: &DeleteToStart, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(0, window, cx);
    }

    fn delete_to_end(&mut self, _: &DeleteToEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            self.select_to(self.prev(self.cursor()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            self.select_to(self.next(self.cursor()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text.replace(['\n', '\r'], " "), window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() && !self.dotted() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() && !self.dotted() {
            self.copy(&Copy, window, cx);
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(FieldEvent::Submit(self.content.clone()));
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(FieldEvent::Cancel);
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let at = self.index_at(ev.position);
        self.dragging = true;
        self.word_drag = None;
        if ev.modifiers.shift {
            self.select_to(at, cx);
        } else if ev.click_count >= 3 || (ev.click_count == 2 && self.dotted()) {
            self.selected = 0..self.content.len();
            self.reversed = false;
            self.dragging = false;
            cx.notify();
        } else if ev.click_count == 2 {
            self.selected = word_around(&self.content, at);
            self.reversed = false;
            self.word_drag = Some(self.selected.clone());
            cx.notify();
        } else {
            self.move_to(at, cx);
        }
    }

    /// Dragging from where the button went down selects to the mouse, past the box's ends too.
    fn mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            self.dragging = false;
            return;
        }
        let at = self.index_at(ev.position);
        if let Some(w) = self.word_drag.clone() {
            // From the word clicked to the whole word under the mouse.
            let r = word_around(&self.content, at);
            let (sel, rev) = if r.start < w.start {
                (r.start..w.end, true)
            } else {
                (w.start..r.end.max(w.end), false)
            };
            if (sel.clone(), rev) != (self.selected.clone(), self.reversed) {
                self.selected = sel;
                self.reversed = rev;
                cx.notify();
            }
            return;
        }
        if at != self.cursor() {
            self.select_to(at, cx);
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.dragging = false;
    }

    fn index_at(&self, p: Point<Pixels>) -> usize {
        match (&self.last_bounds, &self.last_line) {
            (Some(b), Some(line)) if !self.content.is_empty() => {
                self.text_at(line.closest_index_for_x(p.x - b.left() + self.scroll_x))
            }
            _ => 0,
        }
    }

    fn utf16_at(&self, at: usize) -> usize {
        self.content[..at.min(self.content.len())]
            .chars()
            .map(char::len_utf16)
            .sum()
    }

    fn utf8_at(&self, at: usize) -> usize {
        byte_of_utf16(&self.content, at)
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf16_at(r.start)..self.utf16_at(r.end)
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf8_at(r.start)..self.utf8_at(r.end)
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.range_from_utf16(&range);
        actual.replace(self.range_to_utf16(&r));
        Some(self.content[r].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected),
            reversed: self.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        self.content.replace_range(r.clone(), text);
        let at = r.start + text.len();
        self.selected = at..at;
        self.reversed = false;
        self.marked = None;
        if self.content.is_empty() {
            // The next password typed starts as dots again.
            self.revealed = false;
        }
        cx.emit(FieldEvent::Changed(self.content.clone()));
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        new_selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        self.content.replace_range(r.clone(), text);
        self.marked = (!text.is_empty()).then(|| r.start..r.start + text.len());
        self.selected = composing_selection(r.start, text, new_selected);
        cx.emit(FieldEvent::Changed(self.content.clone()));
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.last_line.as_ref()?;
        let r = self.range_from_utf16(&range);
        let (a, b) = (self.to_shown(r.start), self.to_shown(r.end));
        Some(Bounds::from_corners(
            point(
                bounds.left() + line.x_for_index(a) - self.scroll_x,
                bounds.top(),
            ),
            point(
                bounds.left() + line.x_for_index(b) - self.scroll_x,
                bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.last_bounds?.localize(&p)?;
        let i = self.last_line.as_ref()?.index_for_x(at.x + self.scroll_x)?;
        Some(self.utf16_at(self.text_at(i)))
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let focused = self.focus.is_focused(window);
        div()
            .id("text-field")
            .role(if self.masked {
                gpui::Role::PasswordInput
            } else {
                gpui::Role::TextInput
            })
            // What's typed is said, but never a password.
            .when(!self.masked, |d| d.aria_value(self.content.clone()))
            .when_some(
                (!self.placeholder.is_empty()).then(|| self.placeholder.clone()),
                |d, l| d.aria_label(l),
            )
            .key_context(CONTEXT)
            .track_focus(&crate::reach::stop(&self.focus))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::delete_to_end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::cancel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .overflow_hidden()
            .map(|d| {
                if self.snug {
                    d.h_full().px_1p5().items_center()
                } else {
                    d.px_2().py_1()
                }
            })
            .when(!self.bare, |d| {
                d.bg(t.bg)
                    .border_1()
                    .border_color(if focused { t.accent } else { t.line_strong })
                    .rounded(crate::theme::size::r8())
            })
            .child(Line { field: cx.entity() })
            .when(self.masked, |d| d.items_center().child(self.eye(cx)))
    }
}

/// `field` in a group called `words`, for a label drawn beside it that a screen reader would
/// otherwise not join to it.
pub fn named(words: &'static str, field: Entity<TextField>) -> impl IntoElement {
    div()
        .id(words)
        .role(gpui::Role::Group)
        .aria_label(words)
        .child(field)
}

/// A field made with `set_in_row` in a row of a fixed height: it takes the room the row's
/// other parts leave, its whole height but a thin edge above and below.
pub fn in_row(field: Entity<TextField>) -> gpui::Div {
    div().flex_1().min_w_0().h_full().py(px(2.)).child(field)
}

/// The same between words that aren't edited: the folders joined on a tree's row
/// (`folder::around`).
pub fn in_row_between((before, after): (String, String), field: Entity<TextField>) -> gpui::Div {
    if before.is_empty() && after.is_empty() {
        return in_row(field);
    }
    let words = |s: String| {
        (!s.is_empty()).then(|| {
            div()
                .flex_none()
                .max_w(gpui::relative(0.4))
                .truncate()
                .child(s)
        })
    };
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_row()
        .items_center()
        .children(words(before))
        .child(in_row(field))
        .children(words(after))
}

/// The field's text, caret and selection, drawn by hand so the system's text input knows where
/// they are.
struct Line {
    field: Entity<TextField>,
}

/// The word (letters, digits, `_`) at byte `at`, for a double-click; else the one character there.
pub(crate) fn word_around(text: &str, at: usize) -> Range<usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let at = at.min(text.len());
    let mut start = at;
    while let Some(c) = text[..start].chars().next_back().filter(|&c| is_word(c)) {
        start -= c.len_utf8();
    }
    let mut end = at;
    while let Some(c) = text[end..].chars().next().filter(|&c| is_word(c)) {
        end += c.len_utf8();
    }
    if start == end {
        end = text[at..].chars().next().map_or(at, |c| at + c.len_utf8());
    }
    start..end
}

/// Where a move by words from byte `at` of `text` stops, forward or back: past the spaces and
/// signs next to it, then past the letters, digits and underscores of the word after them.
pub(crate) fn word_edge(text: &str, at: usize, forward: bool) -> usize {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut at = at.min(text.len());
    for word in [false, true] {
        loop {
            let c = if forward {
                text[at..].chars().next()
            } else {
                text[..at].chars().next_back()
            };
            match c {
                Some(c) if is_word(c) == word => {
                    if forward {
                        at += c.len_utf8();
                    } else {
                        at -= c.len_utf8();
                    }
                }
                _ => break,
            }
        }
    }
    at
}

/// Where a caret at `x` (on the screen) is drawn: on whole device pixels and as wide everywhere
/// (2 at 1×, 3 at 2×), never left of `left`, the edge of the box it's in. Drawn where it falls,
/// a thin bar is blended across the pixels it covers part of, so it looked thicker in one
/// place than another, and at the box's edge could fade almost away.
pub fn caret_bounds(
    x: Pixels,
    left: Pixels,
    top: Pixels,
    height: Pixels,
    scale: f32,
) -> Bounds<Pixels> {
    let s = scale.max(0.5);
    let dev = |v: Pixels| f32::from(v) * s;
    let at = dev(x).round().max(dev(left).ceil());
    let w = (1.5 * s).round().max(1.0);
    Bounds::new(point(px(at / s), top), size(px(w / s), height))
}

/// The scroll offset (how far the text is moved left) that keeps a caret at `caret` in a box
/// `width` wide, starting from `scroll`. The text is `text_w` wide. A little room is left to
/// the right of the caret so it isn't against the edge.
fn scroll_for_caret(scroll: Pixels, caret: Pixels, width: Pixels, text_w: Pixels) -> Pixels {
    let room = px(2.);
    let mut s = scroll;
    if caret + room - s > width {
        s = caret + room - width;
    }
    if caret - s < px(0.) {
        s = caret;
    }
    // Don't leave empty space on the right when text was deleted.
    let most = (text_w + room - width).max(px(0.));
    s.clamp(px(0.), most)
}

/// `text` cut to fit `width`, ending in an ellipsis when it was cut. `measure` gives a
/// string's width.
fn ellipsize(text: &str, width: Pixels, measure: impl Fn(&str) -> Pixels) -> String {
    if measure(text) <= width {
        return text.to_string();
    }
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    // The most characters that fit with the ellipsis: binary search over char counts.
    let (mut lo, mut hi) = (0, ends.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cut = format!("{}…", &text[..ends[mid]]);
        if measure(&cut) <= width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    format!("{}…", &text[..ends[lo]])
}

struct Prepainted {
    scroll: Pixels,
    line: Option<ShapedLine>,
    caret: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for Line {
    type RequestLayoutState = ();
    type PrepaintState = Prepainted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // Grows to fill the field (a flex row) rather than taking 100% of it: a percentage
        // width came out as 0 in a column whose width wasn't known yet (the book's Info), which
        // scrolled the whole text out of sight.
        let style = Style {
            flex_grow: 1.,
            flex_shrink: 1.,
            flex_basis: px(0.).into(),
            min_size: gpui::Size {
                width: px(0.).into(),
                height: gpui::Length::Auto,
            },
            size: gpui::Size {
                width: gpui::Length::Auto,
                height: window.line_height().into(),
            },
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepainted {
        let t = theme(cx);
        let field = self.field.read(cx);
        let hinting = field.content.is_empty() && !field.placeholder.is_empty();
        let text: SharedString = if hinting {
            field.placeholder.clone()
        } else {
            field.shown().into()
        };
        let style = window.text_style();
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color: if hinting { t.muted.into() } else { style.color },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let marked = field
            .marked
            .as_ref()
            .map(|m| field.to_shown(m.start)..field.to_shown(m.end));
        let runs = match &marked {
            Some(m) => [
                TextRun {
                    len: m.start,
                    ..run.clone()
                },
                TextRun {
                    len: m.end - m.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: text.len() - m.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect(),
            None => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let shape = |text: SharedString, runs: &[TextRun], window: &mut Window| {
            window.text_system().shape_line(text, font_size, runs, None)
        };
        // A hint longer than the box is cut with an ellipsis.
        let (text, runs) = if hinting {
            let cut = {
                let probe = |s: &str| {
                    let r = TextRun {
                        len: s.len(),
                        ..runs[0].clone()
                    };
                    window
                        .text_system()
                        .shape_line(s.to_string().into(), font_size, &[r], None)
                        .width
                };
                ellipsize(&text, bounds.size.width, probe)
            };
            let r = TextRun {
                len: cut.len(),
                ..runs[0].clone()
            };
            (SharedString::from(cut), vec![r])
        } else {
            (text, runs)
        };
        let line = shape(text, &runs, window);
        let scroll = if hinting {
            px(0.)
        } else {
            let caret_x = line.x_for_index(field.to_shown(field.cursor()));
            scroll_for_caret(field.scroll_x, caret_x, bounds.size.width, line.width)
        };
        let bounds = Bounds::new(point(bounds.left() - scroll, bounds.top()), bounds.size);
        let sel = field.selected.clone();
        let (selection, caret) = if sel.is_empty() {
            let x = line.x_for_index(field.to_shown(field.cursor()));
            let at = caret_bounds(
                bounds.left() + x,
                bounds.left() + scroll,
                bounds.top(),
                bounds.size.height,
                window.scale_factor(),
            );
            (None, Some(fill(at, t.accent)))
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(field.to_shown(sel.start)),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(field.to_shown(sel.end)),
                            bounds.bottom(),
                        ),
                    ),
                    t.text_sel,
                )),
                None,
            )
        };
        Prepainted {
            scroll,
            line: Some(line),
            caret,
            selection,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        pre: &mut Prepainted,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.field.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.field.clone()),
            cx,
        );
        let Some(line) = pre.line.take() else {
            return;
        };
        let scroll = pre.scroll;
        let (selection, caret) = (pre.selection.take(), pre.caret.take());
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(s) = selection {
                window.paint_quad(s);
            }
            let origin = point(bounds.left() - scroll, bounds.top());
            let _ = line.paint(
                origin,
                window.line_height(),
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
            if focus.is_focused(window)
                && let Some(c) = caret
            {
                window.paint_quad(c);
            }
        });
        self.field.update(cx, |f, _| {
            f.scroll_x = scroll;
            f.last_line = Some(line);
            f.last_bounds = Some(bounds);
        });
    }
}

/// The byte of `text` that is `at` UTF-16 units in, on a character's start.
pub(crate) fn byte_of_utf16(text: &str, at: usize) -> usize {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n >= at {
            return i;
        }
        n += c.len_utf16();
    }
    text.len()
}

/// The selection while an input method composes `text` at byte `start`: it gives its caret
/// in UTF-16 units of `text` alone, not of the whole field.
pub(crate) fn composing_selection(
    start: usize,
    text: &str,
    sel: Option<Range<usize>>,
) -> Range<usize> {
    match sel {
        Some(s) => start + byte_of_utf16(text, s.start)..start + byte_of_utf16(text, s.end),
        None => start + text.len()..start + text.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field in a row (a new folder's name) as tall as the row but a thin edge, in a compact
    /// row and a roomy one, rather than taller than the row.
    #[gpui::test]
    fn a_field_in_a_row_fits_inside_it(cx: &mut gpui::TestAppContext) {
        struct Row(Entity<TextField>, f32);
        impl Render for Row {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().text_sm().child(
                    div()
                        .debug_selector(|| "row".into())
                        .h(px(self.1))
                        .flex()
                        .items_center()
                        .child(in_row(self.0.clone()).debug_selector(|| "slot".into())),
                )
            }
        }
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ))
        });
        for h in [26., 32.] {
            let (_, cx) = cx.add_window_view(|_, cx| {
                let f = cx.new(|cx| {
                    let mut f = TextField::new("New folder", 0..10, cx);
                    f.set_in_row();
                    f
                });
                Row(f, h)
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let row = cx.debug_bounds("row").unwrap();
            let slot = cx.debug_bounds("slot").unwrap();
            assert_eq!(row.size.height, px(h));
            assert_eq!(slot.origin.y, row.origin.y);
            assert_eq!(
                slot.size.height,
                px(h),
                "the slot is the row, with 2 px inside it"
            );
        }
    }

    #[gpui::test]
    fn a_password_is_dots_until_its_button_shows_it(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ))
        });
        let (field, cx) = cx.add_window_view(|_, cx| TextField::new("", 0..0, cx).masked());
        field.update_in(cx, |f, window, cx| {
            // Nothing typed, and none saved that may be shown.
            f.reveal(cx);
            assert!(f.dotted());
            f.replace_text_in_range(None, "pä", window, cx);
            assert_eq!(f.shown(), "••");
            f.choose_all(cx);
            f.copy(&Copy, window, cx);
            assert!(cx.read_from_clipboard().is_none());
            f.reveal(cx);
            assert_eq!(f.shown(), "pä");
            f.copy(&Copy, window, cx);
            let copied = cx.read_from_clipboard().and_then(|c| c.text());
            assert_eq!(copied.as_deref(), Some("pä"));
            f.reveal(cx);
            assert_eq!(f.shown(), "••");
            // Emptied while it's seen, the next one starts as dots.
            f.reveal(cx);
            f.choose_all(cx);
            f.replace_text_in_range(None, "", window, cx);
            f.replace_text_in_range(None, "x", window, cx);
            assert_eq!(f.shown(), "•");
            // The saved one, only when nothing is typed.
            f.set_saved(Some(Box::new(|| Some("kept".into()))));
            f.reveal(cx);
            assert_eq!(f.shown(), "x");
            f.reveal(cx);
            f.set_text("", cx);
            f.reveal(cx);
            assert_eq!((f.shown().as_str(), f.text()), ("kept", "kept"));
        });
    }

    #[test]
    fn a_double_click_picks_the_word_under_it() {
        assert_eq!(word_around("one two_3 four", 5), 4..9);
        assert_eq!(word_around("one two", 3), 0..3);
        assert_eq!(word_around("a, b", 2), 2..3);
        assert_eq!(word_around("", 0), 0..0);
        assert_eq!(word_around("café au", 2), 0..5);
    }

    #[test]
    fn a_composed_caret_counts_within_what_is_composed() {
        // Telex turns "tu" + "w" into "tư": the input method marks "ư" at byte 1 with its
        // caret after it, at UTF-16 unit 1 of "ư", which is byte 3 of "tư", not 2.
        assert_eq!(composing_selection(1, "ư", Some(1..1)), 3..3);
        assert_eq!(composing_selection(1, "ư", None), 3..3);
        assert_eq!(composing_selection(4, "日本", Some(0..2)), 4..10);
        assert_eq!(composing_selection(0, "a😀b", Some(3..3)), 5..5);
        assert_eq!(composing_selection(2, "ab", Some(9..9)), 4..4);
    }

    #[test]
    fn a_caret_is_on_whole_pixels_and_as_wide_everywhere() {
        let at = |x: f32, scale: f32| {
            let b = caret_bounds(px(x), px(10.), px(0.), px(20.), scale);
            (f32::from(b.origin.x), f32::from(b.size.width))
        };
        assert_eq!(at(20.3, 1.), (20., 2.));
        assert_eq!(at(20.7, 1.), (21., 2.));
        assert_eq!(at(20.3, 2.), (20.5, 1.5));
        // Not left of the box, where it would be cut off.
        assert_eq!(at(9.6, 1.), (10., 2.));
        assert_eq!(at(10.2, 1.), (10., 2.));
        assert_eq!(at(10.2, 1.5), (10., 2. / 1.5));
    }

    #[test]
    fn scroll_follows_the_caret() {
        let w = px(100.);
        // Fits: no scroll.
        assert_eq!(scroll_for_caret(px(0.), px(50.), w, px(50.)), px(0.));
        // Typing past the end scrolls so the caret sits at the right edge.
        let s = scroll_for_caret(px(0.), px(150.), w, px(150.));
        assert_eq!(s, px(52.));
        // Moving the caret back left scrolls back to it.
        assert_eq!(scroll_for_caret(s, px(20.), w, px(150.)), px(20.));
        // Home shows the start.
        assert_eq!(scroll_for_caret(px(52.), px(0.), w, px(150.)), px(0.));
        // Deleting text doesn't leave a gap on the right.
        assert_eq!(scroll_for_caret(px(52.), px(60.), w, px(60.)), px(0.));
        // A caret already in view keeps the scroll.
        assert_eq!(scroll_for_caret(px(30.), px(80.), w, px(150.)), px(30.));
    }

    #[test]
    fn words_are_crossed_with_the_signs_before_them() {
        let t = "my-file_2.txt  été";
        assert_eq!(word_edge(t, 0, true), 2);
        assert_eq!(word_edge(t, 2, true), 9);
        assert_eq!(word_edge(t, 9, true), 13);
        assert_eq!(word_edge(t, 13, true), t.len());
        assert_eq!(word_edge(t, t.len(), true), t.len());
        assert_eq!(word_edge(t, t.len(), false), 15);
        assert_eq!(word_edge(t, 15, false), 10);
        assert_eq!(word_edge(t, 10, false), 3);
        assert_eq!(word_edge(t, 3, false), 0);
        assert_eq!(word_edge(t, 0, false), 0);
    }

    #[test]
    fn long_hints_are_cut_with_an_ellipsis() {
        let ten = |s: &str| px(10. * s.chars().count() as f32);
        assert_eq!(ellipsize("abc", px(30.), ten), "abc");
        assert_eq!(ellipsize("abcdefgh", px(50.), ten), "abcd…");
        assert_eq!(ellipsize("abcdefgh", px(5.), ten), "…");
    }
}
