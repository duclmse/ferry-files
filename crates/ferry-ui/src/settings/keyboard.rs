//! Settings > Keyboard: each command's keys, changed by pressing the new one (`crate::keys`); a
//! command can be given more keys besides.

use super::*;
use crate::keys::{self, COMMANDS};
use crate::scrollbar::Scrollbars;
use crate::text_field::{FieldEvent, TextField};

/// What the Keyboard tab holds: the command whose new key is awaited, and what listens for it.
#[derive(Default)]
pub(super) struct Keyboard {
    pub(super) waiting: Option<&'static str>,
    /// The key awaited is another one for the command, rather than its key changed.
    adding: bool,
    listening: Option<gpui::Subscription>,
    /// The box that finds commands or keys, made when the tab is first drawn.
    query: Option<(gpui::Entity<TextField>, gpui::Subscription)>,
    /// A command's menu, right-clicked: where, and the command.
    menu: Option<(gpui::Point<gpui::Pixels>, &'static str)>,
    /// The box gets the keyboard when next drawn (opened as Keyboard Shortcuts).
    pub(super) focus_query: bool,
}

impl SettingsView {
    /// Gives the box that finds commands the keyboard, once it's drawn.
    pub(super) fn focus_key_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.keyboard.focus_query) {
            if let Some((f, _)) = &self.keyboard.query {
                window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx));
            }
        }
    }

    /// Waits for the next key pressed, as command `id`'s: its key, or with `adding` another.
    fn listen(&mut self, id: &'static str, adding: bool, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let sub = cx.intercept_keystrokes(move |ev, _, cx| {
            if keys::only_modifiers(&ev.keystroke) {
                return;
            }
            cx.stop_propagation();
            let key = if ev.keystroke.key == "escape"
                && ev.keystroke.modifiers.number_of_modifiers() == 0
            {
                None
            } else {
                Some(keys::as_binding(&ev.keystroke))
            };
            let _ = me.update(cx, |this, cx| this.got_key(key, cx));
        });
        self.keyboard.waiting = Some(id);
        self.keyboard.adding = adding;
        self.keyboard.listening = Some(sub);
        self.note = Some((
            if adding {
                "Press the key to add, or Escape to add none."
            } else {
                "Press the new key, or Escape to leave it."
            }
            .into(),
            false,
        ));
        cx.notify();
    }

    fn got_key(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        let Some(id) = self.keyboard.waiting.take() else {
            return;
        };
        self.keyboard.listening = None;
        self.note = None;
        if let Some(key) = key {
            let p = prefs(cx);
            let ctx = COMMANDS.iter().find(|c| c.id == id).map(|c| c.context);
            // Another command has it, where this one works: it's taken from that one, its own
            // key or one given it, which is left without it.
            let taken = COMMANDS
                .iter()
                .find(|c| c.id != id && Some(c.context) == ctx && keys_of(&p, c.id).contains(&key));
            if let Some(other) = taken {
                let (oid, k) = (other.id, key.clone());
                self.set(move |p| take_key(p, oid, &k), cx);
                self.note = Some((
                    format!(
                        "{} was {}'s key: it's this one's now.",
                        keys::shown(&key),
                        other.what
                    ),
                    false,
                ));
            }
            if !self.keyboard.adding {
                self.set_key(id, Some(key), cx);
            } else if !keys_of(&p, id).contains(&key) {
                self.set(
                    move |p| p.more_keys.entry(id.to_string()).or_default().push(key),
                    cx,
                );
                self.bind_keys(cx);
            }
        }
        cx.notify();
    }

    /// Takes `key` off command `id`'s further keys.
    fn drop_key(&mut self, id: &'static str, key: String, cx: &mut Context<Self>) {
        self.set(
            move |p| {
                if let Some(v) = p.more_keys.get_mut(id) {
                    v.retain(|k| *k != key);
                    if v.is_empty() {
                        p.more_keys.remove(id);
                    }
                }
            },
            cx,
        );
        self.bind_keys(cx);
    }

    fn bind_keys(&self, cx: &mut Context<Self>) {
        let p = prefs(cx);
        keys::bind_all(&p.keys, &p.more_keys, cx);
    }

    /// Gives command `id` `key`; None puts its own back, alone.
    fn set_key(&mut self, id: &'static str, key: Option<String>, cx: &mut Context<Self>) {
        self.set(
            move |p| match key {
                Some(k) => {
                    // No longer also one of its further keys.
                    if let Some(v) = p.more_keys.get_mut(id) {
                        v.retain(|o| *o != k);
                    }
                    p.keys.insert(id.to_string(), k);
                }
                None => {
                    p.keys.remove(id);
                    p.more_keys.remove(id);
                }
            },
            cx,
        );
        self.bind_keys(cx);
    }

    /// Puts every command's own key back, and only that.
    fn reset_all_keys(&mut self, cx: &mut Context<Self>) {
        self.set(
            |p| {
                p.keys.clear();
                p.more_keys.clear();
            },
            cx,
        );
        self.bind_keys(cx);
        self.note = Some(("Every command has its own key again.".into(), false));
        cx.notify();
    }

    pub(super) fn keys(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let p = prefs(cx);
        let field = self
            .keyboard
            .query
            .get_or_insert_with(|| {
                let f = cx.new(|cx| {
                    let mut f = TextField::new("", 0..0, cx);
                    f.set_hint("Search commands or keys");
                    f
                });
                let sub = cx.subscribe(&f, |_, _, _: &FieldEvent, cx| cx.notify());
                (f, sub)
            })
            .0
            .clone();
        let q = field.read(cx).text().trim().to_lowercase();
        let shows = |what: &str, key: &str| {
            q.is_empty() || what.to_lowercase().contains(&q) || key.to_lowercase().contains(&q)
        };
        let commands: Vec<(usize, &keys::Command)> = COMMANDS
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                let shown: Vec<String> = keys_of(&p, c.id).iter().map(|k| keys::shown(k)).collect();
                shows(c.what, &shown.join(" "))
            })
            .collect();
        let k = crate::pane::keys;
        // Keys that are the same everywhere, not commands to change: found by the box too.
        let fixed: Vec<(&str, &str, String)> = [
            ("Browse dialog", "Back", k("⌘[", "Ctrl+[")),
            ("Browse dialog", "Forward", k("⌘]", "Ctrl+]")),
            (
                "Browse dialog",
                "The folder it's in",
                k("⌘↑ or ⌫", "Ctrl+Up or Backspace"),
            ),
            (
                "Browse dialog",
                "Go into the folder picked",
                k("⌘↓", "Ctrl+Down"),
            ),
            ("Browse dialog", "New folder", k("⇧⌘N", "Ctrl+Shift+N")),
            (
                "Browse dialog",
                "Show or hide hidden files",
                k("⇧⌘.", "Ctrl+Shift+."),
            ),
            (
                "Browse dialog",
                "Type a path",
                k("⌘L, / or ~", "Ctrl+L, / or ~"),
            ),
            ("Browse dialog", "Rename", "F2"),
            (
                "Browse dialog",
                "Move to the Trash",
                k("⌘⌫", "Ctrl+Backspace"),
            ),
            (
                "Browse dialog",
                "Put back what went to the Trash",
                k("⌘Z", "Ctrl+Z"),
            ),
            ("Browse dialog", "Go to a name", "Type its first letters"),
            ("Menus and dialogs", "Close", "Esc"),
            ("Forms", "The next field", "Tab"),
        ]
        .into_iter()
        .map(|(place, what, key)| (place, what, key.to_string()))
        .filter(|(place, what, key)| shows(&format!("{place} {what}"), key))
        .collect();
        let none = commands.is_empty() && fixed.is_empty();
        // The box stays on top; only the list under it scrolls.
        div()
            .size_full()
            .pt_4()
            .px_4()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .pb_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(field))
                    .child(icon_button(
                        "key-reset-all",
                        Icon::Restore,
                        "Reset all shortcuts: every command gets its own key back",
                        !p.keys.is_empty() || !p.more_keys.is_empty(),
                        t,
                        cx.listener(|this, _, _, cx| this.reset_all_keys(cx)),
                    )),
            )
            .child(
                div()
                    .id("keys-list")
                    .flex_1()
                    .min_h_0()
                    .pb_4()
                    .overflow_y_scroll()
            .when(none, |d| {
                d.child(
                    div()
                        .py_2()
                        .text_color(t.muted)
                        .child("No command or key matches."),
                )
            })
            .children(commands.into_iter().map(|(i, c)| {
                let own = own_keys(&p, c.id);
                let more = p.more_keys.get(c.id).cloned().unwrap_or_default();
                let waiting = self.keyboard.waiting == Some(c.id);
                let (changing, adding) = (
                    waiting && !self.keyboard.adding,
                    waiting && self.keyboard.adding,
                );
                let id = c.id;
                div()
                    .id(("key-row", i))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.keyboard.menu = Some((ev.position, id));
                            cx.notify();
                        }),
                    )
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(t.line)
                    .child(div().flex_1().min_w_0().child(c.what))
                    .map(|d| {
                        if changing {
                            d.child(div().text_color(t.accent).child("Press a key…"))
                        } else if own.is_empty() {
                            d.child(key_cap("None", t.muted, t))
                        } else {
                            let fg = if p.keys.contains_key(id) { t.accent } else { t.text };
                            d.children(own.iter().map(|k| key_cap(keys::shown(k), fg, t)))
                        }
                    })
                    .children(more.into_iter().enumerate().map(|(j, k)| {
                        let shown = keys::shown(&k);
                        key_cap(shown, t.accent, t)
                            .pr_0()
                            .child(icon_button(
                                SharedString::from(format!("key-drop-{i}-{j}")),
                                Icon::Close,
                                "Remove this key",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| {
                                    this.drop_key(id, k.clone(), cx)
                                }),
                            ))
                    }))
                    .when(adding, |d| {
                        d.child(div().text_color(t.accent).child("Press a key…"))
                    })
                    .child(
                        div()
                            .flex_none()
                            .rounded(crate::theme::size::r8())
                            .when(changing, |d| d.bg(t.hover_strong))
                            .child(icon_button(
                                ("key-change", i),
                                Icon::Edit,
                                "Change the key: press this, then the new key (right-click for more)",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| this.listen(id, false, cx)),
                            )),
                    )
            }))
            .when(!fixed.is_empty(), |d| {
                d.child(
                    div()
                        .pt_4()
                        .pb_1()
                        .text_color(t.muted)
                        .child("Keys that stay as they are"),
                )
                .children(fixed.into_iter().map(|(place, what, key)| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .border_b_1()
                        .border_color(t.line)
                        .child(div().flex_1().min_w_0().child(what))
                        .child(div().flex_none().text_xs().text_color(t.subtle).child(place))
                        .child(key_cap(key, t.text, t))
                }))
            })
                    .scrollbars(),
            )
            .into_any_element()
    }

    /// A command's menu: change its key, add another, or put its own back.
    pub(super) fn key_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, id) = self.keyboard.menu?;
        let t = theme(cx);
        let p = prefs(cx);
        let changed = p.keys.contains_key(id) || p.more_keys.contains_key(id);
        let item = |eid: &'static str,
                    ic: Icon,
                    label: &'static str,
                    on: bool,
                    cx: &mut Context<Self>,
                    f: fn(&mut Self, &'static str, &mut Context<Self>)| {
            crate::widgets::menu_item(
                eid,
                ic,
                label,
                "",
                on,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.keyboard.menu = None;
                    f(this, id, cx);
                    cx.notify();
                }),
            )
        };
        let m = crate::widgets::menu_box(t)
            .child(item(
                "key-m-change",
                Icon::Edit,
                "Change the key…",
                true,
                cx,
                |this, id, cx| this.listen(id, false, cx),
            ))
            .child(item(
                "key-m-add",
                Icon::Plus,
                "Add another key…",
                true,
                cx,
                |this, id, cx| this.listen(id, true, cx),
            ))
            .child(crate::widgets::separator(t))
            .child(item(
                "key-m-reset",
                Icon::Restore,
                "Put its own key back, and only that",
                changed,
                cx,
                |this, id, cx| this.set_key(id, None, cx),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("key-menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.keyboard.menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }
}

/// Takes `key` off command `id`: its own (or given) key left empty, or one of the more given it.
fn take_key(p: &mut Prefs, id: &str, key: &str) {
    let own = own_keys(p, id);
    if own.iter().any(|k| k == key) {
        // Its own keys but that one: the first as its key, the rest as more.
        let mut rest = own.into_iter().filter(|k| k != key);
        p.keys
            .insert(id.to_string(), rest.next().unwrap_or_default());
        let rest: Vec<String> = rest.collect();
        if !rest.is_empty() {
            let more = p.more_keys.entry(id.to_string()).or_default();
            for (i, k) in rest.into_iter().enumerate() {
                more.insert(i, k);
            }
        }
    }
    if let Some(v) = p.more_keys.get_mut(id) {
        v.retain(|k| k != key);
        if v.is_empty() {
            p.more_keys.remove(id);
        }
    }
}

/// A key, as on a keycap: its words in a box, in `fg`.
fn key_cap(words: impl Into<SharedString>, fg: gpui::Rgba, t: crate::theme::Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_none()
        .px_1p5()
        .rounded(crate::theme::size::r4())
        .border_1()
        .border_color(t.line_strong)
        .bg(t.side)
        .text_color(fg)
        .child(words.into())
}

/// Every key command `id` has now: its own, then any more given it.
pub(super) fn keys_of(p: &Prefs, id: &str) -> Vec<String> {
    let mut v = own_keys(p, id);
    v.extend(p.more_keys.get(id).into_iter().flatten().cloned());
    v
}

/// Command `id`'s own keys now: the one given in Settings (none, if that's empty), else the
/// keys it comes with.
pub(super) fn own_keys(p: &Prefs, id: &str) -> Vec<String> {
    match p.keys.get(id) {
        Some(k) if k.is_empty() => vec![],
        Some(k) => vec![k.clone()],
        None => COMMANDS
            .iter()
            .find(|c| c.id == id)
            .map_or(vec![], |c| c.defaults()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_taken_goes_from_the_command_that_had_it() {
        let mut p = Prefs::default();
        take_key(&mut p, "to_other", "f5");
        assert!(keys_of(&p, "to_other").is_empty());
        p.more_keys.insert("to_other".into(), vec!["f9".into()]);
        take_key(&mut p, "to_other", "f9");
        assert!(!p.more_keys.contains_key("to_other"));
    }

    #[test]
    fn a_key_taken_from_those_a_command_comes_with_leaves_it_the_others() {
        let mut p = Prefs::default();
        assert_eq!(keys_of(&p, "up"), ["secondary-up", "alt-up", "backspace"]);
        take_key(&mut p, "up", "secondary-up");
        assert_eq!(keys_of(&p, "up"), ["alt-up", "backspace"]);
    }

    #[test]
    fn a_command_has_its_key_then_the_more_given_it() {
        let mut p = Prefs::default();
        assert_eq!(keys_of(&p, "to_other"), ["f5"]);
        p.more_keys
            .insert("to_other".into(), vec!["secondary-shift-c".into()]);
        assert_eq!(keys_of(&p, "to_other"), ["f5", "secondary-shift-c"]);
        // A command left with no key of its own still has the others.
        p.keys.insert("to_other".into(), String::new());
        assert_eq!(keys_of(&p, "to_other"), ["secondary-shift-c"]);
    }
}
