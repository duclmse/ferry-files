//! Settings > Keyboard: each command's key, changed by pressing the new one (`crate::keys`).

use super::*;
use crate::keys::{self, COMMANDS};
use crate::text_field::{FieldEvent, TextField};

/// What the Keyboard tab holds: the command whose new key is awaited, and what listens for it.
#[derive(Default)]
pub(super) struct Keyboard {
    pub(super) waiting: Option<&'static str>,
    listening: Option<gpui::Subscription>,
    /// The box that finds commands or keys, made when the tab is first drawn.
    query: Option<(gpui::Entity<TextField>, gpui::Subscription)>,
}

impl SettingsView {
    /// Waits for the next key pressed, as command `id`'s.
    fn listen(&mut self, id: &'static str, cx: &mut Context<Self>) {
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
        self.keyboard.listening = Some(sub);
        self.note = Some(("Press the new key, or Escape to leave it.".into(), false));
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
            // Another command already has it, where this one works.
            let taken = COMMANDS
                .iter()
                .find(|c| c.id != id && Some(c.context) == ctx && current(&p, c.id) == key);
            if let Some(other) = taken {
                self.note = Some((
                    format!(
                        "{} is {}'s key. Give that one another key first.",
                        keys::shown(&key),
                        other.what
                    ),
                    true,
                ));
                cx.notify();
                return;
            }
            self.set_key(id, Some(key), cx);
        }
        cx.notify();
    }

    /// Gives command `id` `key`; None puts its own back.
    fn set_key(&mut self, id: &'static str, key: Option<String>, cx: &mut Context<Self>) {
        self.set(
            move |p| match key {
                Some(k) => {
                    p.keys.insert(id.to_string(), k);
                }
                None => {
                    p.keys.remove(id);
                }
            },
            cx,
        );
        let changed = prefs(cx).keys;
        keys::bind_all(&changed, cx);
    }

    /// Puts every command's own key back.
    fn reset_all_keys(&mut self, cx: &mut Context<Self>) {
        self.set(|p| p.keys.clear(), cx);
        keys::bind_all(&prefs(cx).keys, cx);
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
            .filter(|(_, c)| shows(c.what, &keys::shown(&current(&p, c.id))))
            .collect();
        let also: Vec<_> = KEYS
            .iter()
            .filter(|(what, m, o)| shows(what, if cfg!(target_os = "macos") { m } else { o }))
            .collect();
        let none = commands.is_empty() && also.is_empty();
        div()
            .p_4()
            .flex()
            .flex_col()
            .child(
                div()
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
                        !p.keys.is_empty(),
                        t,
                        cx.listener(|this, _, _, cx| this.reset_all_keys(cx)),
                    )),
            )
            .child(div().pb_2().text_color(t.muted).child(
                "Change a key by pressing Change, then the new key. Escape leaves it as it was.",
            ))
            .when(none, |d| {
                d.child(
                    div()
                        .py_2()
                        .text_color(t.muted)
                        .child("No command or key matches."),
                )
            })
            .children(commands.into_iter().map(|(i, c)| {
                let key = current(&p, c.id);
                let changed = p.keys.contains_key(c.id);
                let waiting = self.keyboard.waiting == Some(c.id);
                let id = c.id;
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(t.line)
                    .child(div().flex_1().child(c.what))
                    .child(
                        div()
                            .text_color(if changed { t.accent } else { t.muted })
                            .child(if waiting {
                                "Press a key…".to_string()
                            } else {
                                keys::shown(&key)
                            }),
                    )
                    .child(word_button(
                        ("key-change", i),
                        None,
                        "Change",
                        waiting,
                        t,
                        cx.listener(move |this, _, _, cx| this.listen(id, cx)),
                    ))
                    .when(changed, |d| {
                        d.child(icon_button(
                            ("key-reset", i),
                            Icon::Restore,
                            "Put its own key back",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.set_key(id, None, cx)),
                        ))
                    })
            }))
            .when(!also.is_empty(), |d| {
                d.child(div().pt_4().pb_2().text_color(t.muted).child("Also"))
            })
            .children(also.into_iter().map(|(what, m, o)| {
                div()
                    .flex()
                    .flex_row()
                    .py_1()
                    .border_b_1()
                    .border_color(t.line)
                    .child(div().flex_1().child(*what))
                    .child(
                        div()
                            .text_color(t.muted)
                            .child(if cfg!(target_os = "macos") { *m } else { *o }),
                    )
            }))
            .into_any_element()
    }
}

/// Command `id`'s key now: the one given in Settings, else its own.
pub(super) fn current(p: &Prefs, id: &str) -> String {
    p.keys.get(id).cloned().unwrap_or_else(|| {
        COMMANDS
            .iter()
            .find(|c| c.id == id)
            .map_or(String::new(), |c| c.key.to_string())
    })
}
