//! The window's buttons reached from the keyboard. ⌘F6 (Ctrl+F6) goes to the next one and
//! ⇧⌘F6 to the one before; there, Tab and ⇧Tab go on, Space and Enter press it, and Esc goes
//! back to the files.
//!
//! GPUI gives the keyboard to whatever can have it when it's clicked, so buttons that always
//! could would take it from the files at every click. They can only once this starts, until the
//! mouse is pressed.

use gpui::{App, FocusHandle, Global, KeyBinding, Rgba, WeakFocusHandle, Window, actions};
use std::cell::Cell;

actions!(reach, [NextControl, PrevControl, Leave]);

/// The key context of a button while it can be reached.
pub const CONTEXT: &str = "Control";

/// Dialogs whose own box has the keyboard: Tab in one goes to its buttons.
const DIALOGS: &str = "OverSettings || OverSpace || OverOptions || OverMerge || OverClash";

thread_local! {
    /// The ring's colour while buttons can be reached. Read as every button is built, which has
    /// no `App` at hand.
    static RING: Cell<Option<Rgba>> = const { Cell::new(None) };
}

/// What had the keyboard when it started.
struct Before(Option<WeakFocusHandle>);

impl Global for Before {}

pub fn bind_keys(cx: &mut App) {
    let on = Some(CONTEXT);
    let keys: Vec<KeyBinding> = vec![
        crate::keys::key("secondary-f6", NextControl, Some("Ferry"), cx),
        crate::keys::key("secondary-shift-f6", PrevControl, Some("Ferry"), cx),
        crate::keys::key("tab", NextControl, Some(DIALOGS), cx),
        crate::keys::key("shift-tab", PrevControl, Some(DIALOGS), cx),
        crate::keys::key("tab", NextControl, on, cx),
        crate::keys::key("shift-tab", PrevControl, on, cx),
        crate::keys::key("escape", Leave, on, cx),
        // They press it, whatever they do in the files or the dialog around it.
        crate::keys::key("enter", gpui::NoAction, on, cx),
        crate::keys::key("space", gpui::NoAction, on, cx),
    ];
    cx.bind_keys(keys);
}

pub fn ring() -> Option<Rgba> {
    RING.get()
}

pub fn on() -> bool {
    RING.get().is_some()
}

/// `f`, one of the places gone to while buttons can be reached (the files, a field).
pub fn stop(f: &FocusHandle) -> FocusHandle {
    f.clone().tab_stop(on())
}

fn at_control(window: &Window) -> bool {
    window.context_stack().iter().any(|c| c.contains(CONTEXT))
}

/// Goes to the next button or field (or the one before), staying in the layer whose key context
/// is `over` when one covers the window.
pub fn step(back: bool, over: Option<&'static str>, window: &mut Window, cx: &mut App) {
    if on() {
        return go(back, over, window, cx);
    }
    RING.set(Some(crate::theme::theme(cx).accent));
    let before = window.focused(cx).map(|f| f.downgrade());
    cx.set_global(Before(before));
    window.refresh();
    // The buttons are only there to go to once they've been drawn again: a callback runs before
    // its frame is drawn, so it's the second one that finds them.
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| go(back, over, window, cx))
    });
}

fn go(back: bool, over: Option<&'static str>, window: &mut Window, cx: &mut App) {
    let start = window.focused(cx);
    let mut first = None;
    loop {
        if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        let now = window.focused(cx);
        let inside = |c: &gpui::KeyContext| over.is_some_and(|o| c.contains(o));
        if over.is_none() || window.context_stack().iter().any(inside) {
            return;
        }
        // All the way round, and none of them in the layer.
        if now.is_none() || now == start || now == first {
            if let Some(f) = start {
                window.focus(&f, cx);
            }
            return;
        }
        first = first.or(now);
    }
}

/// Ends it: buttons take no keyboard any more, and what had it before has it again, else `files`.
pub fn end(files: &FocusHandle, window: &mut Window, cx: &mut App) {
    if RING.take().is_none() {
        return;
    }
    window.refresh();
    if at_control(window) || window.focused(cx).is_none() {
        give_back(files, window, cx);
    }
}

/// The mouse was pressed: ends it too, once the press has gone where it goes.
pub fn end_by_mouse(files: FocusHandle, window: &mut Window) {
    if RING.take().is_none() {
        return;
    }
    window.refresh();
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| mend(&files, window, cx))
    });
}

/// After a draw, gives the keyboard back when the button that had it is gone (a menu's item, a
/// panel closed).
pub fn mend(files: &FocusHandle, window: &mut Window, cx: &mut App) {
    if window.focused(cx).is_none_or(|f| !f.is_rendered(window)) {
        give_back(files, window, cx);
    }
}

fn give_back(files: &FocusHandle, window: &mut Window, cx: &mut App) {
    let before = cx
        .try_global::<Before>()
        .and_then(|b| b.0.as_ref())
        .and_then(|f| f.upgrade())
        .filter(|f| f.is_rendered(window));
    window.focus(before.as_ref().unwrap_or(files), cx);
}
