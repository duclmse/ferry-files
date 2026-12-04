//! Settings > Keyboard: each command's keys, changed by pressing the new one (`crate::keys`); a
//! command can be given more keys besides.

use super::*;
use crate::keys::{self, COMMANDS};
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
}

impl SettingsView {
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
            // Another command already has it, where this one works.
            let taken = COMMANDS
                .iter()
                .find(|c| c.id != id && Some(c.context) == ctx && keys_of(&p, c.id).contains(&key));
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
                        !p.keys.is_empty() || !p.more_keys.is_empty(),
                        t,
                        cx.listener(|this, _, _, cx| this.reset_all_keys(cx)),
                    )),
            )
            .child(div().pb_2().text_color(t.muted).child(
                "Change a key by pressing Change, then the new key; + gives a command another key. Escape leaves it as it was.",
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
                let more = p.more_keys.get(c.id).cloned().unwrap_or_default();
                let changed = p.keys.contains_key(c.id) || !more.is_empty();
                let waiting = self.keyboard.waiting == Some(c.id);
                let (changing, adding) = (
                    waiting && !self.keyboard.adding,
                    waiting && self.keyboard.adding,
                );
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
                            .child(if changing {
                                "Press a key…".to_string()
                            } else {
                                keys::shown(&key)
                            }),
                    )
                    .children(more.into_iter().enumerate().map(|(j, k)| {
                        let shown = keys::shown(&k);
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .text_color(t.accent)
                            .child(shown)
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
                    .child(icon_button(
                        ("key-add", i),
                        Icon::Plus,
                        "Add another key for this command",
                        !waiting,
                        t,
                        cx.listener(move |this, _, _, cx| this.listen(id, true, cx)),
                    ))
                    .child(word_button(
                        ("key-change", i),
                        None,
                        "Change",
                        changing,
                        t,
                        cx.listener(move |this, _, _, cx| this.listen(id, false, cx)),
                    ))
                    .when(changed, |d| {
                        d.child(icon_button(
                            ("key-reset", i),
                            Icon::Restore,
                            "Put its own key back, and only that",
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

/// Every key command `id` has now: its key, then any more given it.
pub(super) fn keys_of(p: &Prefs, id: &str) -> Vec<String> {
    let mut v: Vec<String> = Some(current(p, id))
        .filter(|k| !k.is_empty())
        .into_iter()
        .collect();
    v.extend(p.more_keys.get(id).into_iter().flatten().cloned());
    v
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

#[cfg(test)]
mod tests {
    use super::*;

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
