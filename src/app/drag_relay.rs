//! Drags inside the window, on the Mac. Tauri's handler for files dragged in from Finder answers
//! every drag over the web view itself, so WebKit never sends the page dragover or drop: items
//! dragged to the other pane, a tab, a sidebar section went nowhere. Tauri still says where such
//! a drag is (with no files), so this passes that on as the dragover, dragleave and drop WebKit
//! would have sent, to the element under the pointer, with the text dragstart put in.
//!
//! The drop handlers read what dragstart stored, and dragend clears it, but Tauri's drop can come
//! after the real dragend. So a dragend that comes first is held back until the drop has been
//! sent, or for a moment when the drag ended outside the window.
//!
//! The modifier keys aren't known, so a drop here moves or copies by the default rule (move on
//! the same side, copy between sides).

use std::cell::{Cell, RefCell};

use leptos::prelude::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{DataTransfer, DragEvent, DragEventInit, Element, EventTarget};

use crate::api::Pos;

/// How long a dragend waits for Tauri's drop before going on without it.
const HOLD_MS: u64 = 1000;

#[derive(Default)]
struct State {
    /// A drag started in the page and hasn't ended.
    dragging: Cell<bool>,
    /// Counts drags, so a late timer doesn't end a newer one.
    count: Cell<u32>,
    /// The drop has been sent: the dragend needn't wait.
    dropped: Cell<bool>,
    /// What dragstart put in as text/plain.
    text: RefCell<String>,
    /// Where the last dragover went.
    under: RefCell<Option<Element>>,
    /// The dragend held back, by where it was sent.
    held: RefCell<Option<EventTarget>>,
}

thread_local!(static STATE: State = State::default());

/// Whether this runs: only on the Mac, where Tauri takes the drags (on Windows its handler is off,
/// and on Linux it lets WebKit have drags without files).
pub(super) fn needed() -> bool {
    crate::os::is_mac()
}

/// Starts watching the page's own drags. Call once.
pub(super) fn install() {
    if !needed() {
        return;
    }
    let win = window();
    // In the bubble phase, after the item's own handler has put its text in.
    let start = Closure::<dyn Fn(DragEvent)>::new(|ev: DragEvent| {
        let text = ev
            .data_transfer()
            .and_then(|dt| dt.get_data("text/plain").ok())
            .unwrap_or_default();
        STATE.with(|s| {
            s.dragging.set(true);
            s.count.set(s.count.get().wrapping_add(1));
            s.dropped.set(false);
            *s.text.borrow_mut() = text;
            s.under.borrow_mut().take();
            s.held.borrow_mut().take();
        });
    });
    let _ = win.add_event_listener_with_callback("dragstart", start.as_ref().unchecked_ref());
    start.forget();
    // In the capture phase, so it can be held back before any handler sees it.
    let end = Closure::<dyn Fn(DragEvent)>::new(|ev: DragEvent| {
        if !ev.is_trusted() {
            return;
        }
        let hold = STATE.with(|s| s.dragging.get() && !s.dropped.get());
        if !hold {
            finish();
            return;
        }
        ev.stop_immediate_propagation();
        let count = STATE.with(|s| {
            *s.held.borrow_mut() = ev.target();
            s.count.get()
        });
        set_timeout(
            move || {
                if STATE.with(|s| s.count.get()) == count {
                    release();
                }
            },
            std::time::Duration::from_millis(HOLD_MS),
        );
    });
    let _ = win.add_event_listener_with_callback_and_bool(
        "dragend",
        end.as_ref().unchecked_ref(),
        true,
    );
    end.forget();
}

/// Tauri's drag-enter or drag-over without files: a dragover where the pointer is.
pub(super) fn over(at: &Pos) {
    if !STATE.with(|s| s.dragging.get()) {
        return;
    }
    let Some(el) = element_at(at) else {
        leave();
        return;
    };
    let before = STATE.with(|s| s.under.borrow().clone());
    if before.as_ref() != Some(&el) {
        if let Some(b) = &before {
            send(b, "dragleave", at, Some(&el));
        }
        send(&el, "dragenter", at, before.as_ref());
        STATE.with(|s| *s.under.borrow_mut() = Some(el.clone()));
    }
    send(&el, "dragover", at, None);
}

/// Tauri's drag-leave: the pointer left the window.
pub(super) fn leave() {
    if let Some(b) = STATE.with(|s| s.under.borrow_mut().take()) {
        send(&b, "dragleave", &Pos { x: -1.0, y: -1.0 }, None);
    }
}

/// Tauri's drag-drop without files. False when no drag from the page is going on.
pub(super) fn drop(at: &Pos) -> bool {
    if !STATE.with(|s| s.dragging.get()) {
        return false;
    }
    STATE.with(|s| s.under.borrow_mut().take());
    if let Some(el) = element_at(at) {
        send(&el, "dragover", at, None);
        send(&el, "drop", at, None);
    }
    STATE.with(|s| s.dropped.set(true));
    release();
    true
}

/// Sends the dragend held back, if there is one.
fn release() {
    if let Some(target) = STATE.with(|s| s.held.borrow_mut().take()) {
        finish();
        let init = DragEventInit::new();
        init.set_bubbles(true);
        if let Ok(ev) = DragEvent::new_with_event_init_dict("dragend", &init) {
            let _ = target.dispatch_event(&ev);
        }
    }
}

fn finish() {
    leave();
    STATE.with(|s| s.dragging.set(false));
}

fn element_at(at: &Pos) -> Option<Element> {
    document().element_from_point(at.x as f32, at.y as f32)
}

fn send(el: &Element, kind: &str, at: &Pos, related: Option<&Element>) {
    let init = DragEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(kind != "dragleave");
    init.set_client_x(at.x as i32);
    init.set_client_y(at.y as i32);
    init.set_related_target(related.map(|r| r.unchecked_ref::<EventTarget>()));
    if let Ok(dt) = DataTransfer::new() {
        let _ = dt.set_data("text/plain", &STATE.with(|s| s.text.borrow().clone()));
        init.set_data_transfer(Some(&dt));
    }
    if let Ok(ev) = DragEvent::new_with_event_init_dict(kind, &init) {
        let _ = el.dispatch_event(&ev);
    }
}
