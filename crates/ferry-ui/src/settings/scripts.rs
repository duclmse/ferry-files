//! Settings > Scripts: the scripts folder, the script files and folders added, and the scripts
//! found, each with its shortcut, which runs it on what's picked in the active pane (`App`'s key
//! interceptor).

use super::keyboard::keys_of;
use super::*;
use crate::keys::{self, COMMANDS};
use crate::text_field::{FieldEvent, TextField};
use ferry_core::platform::{app_path, native};
use ferry_core::scripts::{self, ScriptInfo};

/// What the Scripts tab holds.
#[derive(Default)]
pub(super) struct Scripts {
    found: Option<Result<Vec<ScriptInfo>, String>>,
    /// The app's own scripts folder, shown when no other is picked.
    own: String,
    /// The script whose shortcut is awaited, and what listens for it.
    waiting: Option<String>,
    listening: Option<gpui::Subscription>,
    /// The new script's name.
    name: Option<(gpui::Entity<TextField>, gpui::Subscription)>,
    /// The name field is shown: + was clicked.
    naming: bool,
}

/// Whether `k` can be a script's shortcut: one with ⌘, ⌃ or ⌥, or a function key, so typing
/// in a field isn't taken.
fn usable(k: &gpui::Keystroke) -> bool {
    let m = &k.modifiers;
    m.platform
        || m.control
        || m.alt
        || k.key
            .strip_prefix('f')
            .is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)))
}

impl SettingsView {
    /// Shows the new script's name field, to type in.
    pub(super) fn start_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scripts.naming = true;
        if let Some((f, _)) = &self.scripts.name {
            window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
        }
        cx.notify();
    }

    /// Finds the scripts again, and makes the name field the first time.
    pub(super) fn load_scripts(&mut self, cx: &mut Context<Self>) {
        if self.scripts.name.is_none() {
            let f = cx.new(|cx| {
                let mut f = TextField::new("", 0..0, cx);
                f.set_hint("New script's name");
                f
            });
            let sub = cx.subscribe(&f, |this, f, ev: &FieldEvent, cx| match ev {
                FieldEvent::Submit(_) => this.new_script(cx),
                FieldEvent::Cancel => {
                    f.update(cx, |f, cx| f.set_text("", cx));
                    this.scripts.naming = false;
                    cx.notify();
                }
                FieldEvent::Changed(_) => {}
            });
            self.scripts.name = Some((f, sub));
        }
        let p = prefs(cx);
        crate::rules::places_changed(p.script_places.clone(), p.script_folder.clone(), cx);
        self.load_rules(cx);
        cx.spawn(async move |this, cx| {
            let (found, own) = cx
                .background_executor()
                .spawn(async move {
                    let folder = Some(p.script_folder.as_str());
                    let own = scripts::guide()
                        .ok()
                        .and_then(|g| g.rsplit_once('/').map(|(d, _)| d.to_string()))
                        .unwrap_or_default();
                    (scripts::list(&p.script_places, folder), own)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.scripts.found = Some(found);
                this.scripts.own = own;
                cx.notify();
            });
        })
        .detach();
    }

    fn new_script(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.scripts.name.as_ref().map(|n| n.0.clone()) else {
            return;
        };
        let name = f.read(cx).text().to_string();
        if name.trim().is_empty() {
            return;
        }
        let folder = prefs(cx).script_folder;
        match scripts::new_script(&name, Some(&folder)) {
            Ok(path) => {
                f.update(cx, |f, cx| f.set_text("", cx));
                self.scripts.naming = false;
                self.load_scripts(cx);
                cx.emit(SettingsEvent::Edit(path));
            }
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
            }
        }
    }

    pub(super) fn set_script_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        self.set(move |p| p.script_folder = folder, cx);
        self.load_scripts(cx);
    }

    fn set_script_places(&mut self, places: Vec<String>, cx: &mut Context<Self>) {
        self.set(move |p| p.script_places = places, cx);
        self.load_scripts(cx);
    }

    /// Asks for files (or a folder, with `folder`): added to the places, or, with `as_folder`,
    /// used as the scripts folder.
    pub(super) fn pick_scripts(&mut self, folder: bool, as_folder: bool, cx: &mut Context<Self>) {
        let o = gpui::PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: !as_folder,
            prompt: Some(if as_folder { "Use" } else { "Add" }.into()),
        };
        let picked = if folder {
            crate::browse::paths(cx, o)
        } else {
            crate::browse::paths_of(cx, o, crate::browse::SCRIPTS)
        };
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(got))) = picked.await else {
                return;
            };
            let got: Vec<String> = got.iter().map(|p| app_path(p)).collect();
            let _ = this.update(cx, |this, cx| {
                if as_folder {
                    if let Some(f) = got.into_iter().next() {
                        this.set_script_folder(f, cx);
                    }
                } else {
                    let mut places = prefs(cx).script_places;
                    for g in got {
                        if !places.contains(&g) {
                            places.push(g);
                        }
                    }
                    this.set_script_places(places, cx);
                }
            });
        })
        .detach();
    }

    /// Shows the scripts folder in the active pane: the app's, made if it isn't there yet.
    pub(super) fn open_script_folder(&mut self, cx: &mut Context<Self>) {
        let f = prefs(cx).script_folder;
        if f.is_empty() {
            self.show_folder("scripts", cx);
        } else {
            cx.emit(SettingsEvent::ShowFolder(f));
        }
    }

    pub(super) fn guide(&mut self, cx: &mut Context<Self>) {
        match scripts::guide() {
            Ok(path) => cx.emit(SettingsEvent::Edit(path)),
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
            }
        }
    }

    /// Waits for the next key pressed, as the shortcut of the script at `path`.
    fn listen_script(&mut self, path: String, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let sub = cx.intercept_keystrokes(move |ev, _, cx| {
            if keys::only_modifiers(&ev.keystroke) {
                return;
            }
            cx.stop_propagation();
            let k = ev.keystroke.clone();
            let _ = me.update(cx, |this, cx| this.got_script_key(k, cx));
        });
        self.scripts.waiting = Some(path);
        self.scripts.listening = Some(sub);
        self.note = Some((
            "Press the shortcut: Escape to stop, Backspace to take it away.".into(),
            false,
        ));
        cx.notify();
    }

    /// A key pressed while a script waits for its shortcut: Escape stops waiting, Backspace or
    /// Delete takes the shortcut away, a key one of the app's commands has is refused (it's
    /// changed under Keyboard), and any other becomes the script's, taken from another script.
    fn got_script_key(&mut self, k: gpui::Keystroke, cx: &mut Context<Self>) {
        let Some(path) = self.scripts.waiting.take() else {
            return;
        };
        self.scripts.listening = None;
        self.note = None;
        let plain = k.modifiers.number_of_modifiers() == 0;
        match k.key.as_str() {
            "escape" if plain => {}
            "backspace" | "delete" if plain => self.set(
                move |p| {
                    p.script_keys.remove(&path);
                },
                cx,
            ),
            _ if !usable(&k) => {
                self.note = Some((
                    "A script's shortcut needs ⌘, ⌃ or ⌥ with it, or is a function key.".into(),
                    true,
                ))
            }
            _ => {
                let key = keys::as_binding(&k);
                let p = prefs(cx);
                if let Some(c) = COMMANDS.iter().find(|c| keys_of(&p, c.id).contains(&key)) {
                    self.note = Some((
                        format!(
                            "{} is the shortcut of “{}”. Pick another, or change that one under Keyboard.",
                            keys::shown(&key),
                            c.what
                        ),
                        true,
                    ));
                } else {
                    self.set(
                        move |p| {
                            p.script_keys.retain(|_, c| *c != key);
                            p.script_keys.insert(path, key);
                        },
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    /// Stops waiting for a script's shortcut (leaving the tab).
    pub(super) fn stop_script_key(&mut self) {
        if self.scripts.waiting.take().is_some() {
            self.scripts.listening = None;
            self.note = None;
        }
    }

    pub(super) fn scripts_tab(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let p = prefs(cx);
        let shown = |a: &str| native(a).display().to_string();
        let folder = if p.script_folder.is_empty() {
            self.scripts.own.clone()
        } else {
            p.script_folder.clone()
        };
        let row = || {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .py_1()
                .px_1()
                .border_b_1()
                .border_color(t.line)
                .hover(|s| s.bg(t.hover))
        };
        let mut list = div().p_4().flex().flex_col().child(
            row()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(if p.script_folder.is_empty() {
                            "The scripts folder (the app's)"
                        } else {
                            "The scripts folder"
                        })
                        .child(
                            self.path_link("scripts-folder", &folder, false, cx)
                                .text_xs()
                                .text_color(t.muted),
                        ),
                )
                .child(icon_button(
                    "scripts-open",
                    Icon::Folder,
                    "Show in Ferry",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.open_script_folder(cx)),
                ))
                .child(icon_button(
                    "scripts-pick",
                    Icon::FolderSwap,
                    "Use another folder as the scripts folder (new scripts go there)",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.pick_scripts(true, true, cx)),
                ))
                .when(!p.script_folder.is_empty(), |d| {
                    d.child(icon_button(
                        "scripts-own",
                        Icon::Restore,
                        "Use the app's own scripts folder again",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.set_script_folder(String::new(), cx)),
                    ))
                }),
        );
        for (i, place) in p.script_places.iter().enumerate() {
            let gone = place.clone();
            list = list.child(
                row()
                    .child(
                        self.path_link(
                            ("scripts-place", i),
                            place,
                            place.to_lowercase().ends_with(".lua"),
                            cx,
                        )
                        .flex_1(),
                    )
                    .child(icon_button(
                        ("scripts-place-remove", i),
                        Icon::Close,
                        "Remove from the list (the files stay)",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            let places = prefs(cx)
                                .script_places
                                .into_iter()
                                .filter(|p| *p != gone)
                                .collect();
                            this.set_script_places(places, cx)
                        }),
                    )),
            );
        }
        list = list
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .py_2()
                    .child(icon_button(
                        "scripts-add-files",
                        Icon::File,
                        "Add existing script files…",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.pick_scripts(false, false, cx)),
                    ))
                    .child(icon_button(
                        "scripts-add-folder",
                        Icon::FolderPlus,
                        "Add a folder of scripts…",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.pick_scripts(true, false, cx)),
                    ))
                    .child(icon_button(
                        "scripts-again",
                        Icon::Refresh,
                        "Look for scripts again",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.load_scripts(cx)),
                    ))
                    .child(icon_button(
                        "scripts-guide",
                        Icon::FileText,
                        "Scripting guide: what a script can do, with examples",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.guide(cx)),
                    )),
            )
            // The heading, with + on its right, which shows the field for a new script's name
            // (Enter makes it).
            .child(
                div()
                    .pt_4()
                    .pb_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().text_color(t.muted).child("Scripts"))
                    .children(
                        self.scripts
                            .name
                            .as_ref()
                            .filter(|_| self.scripts.naming)
                            .map(|(f, _)| div().w(px(240.)).child(f.clone())),
                    )
                    .child(icon_button(
                        "scripts-new",
                        if self.scripts.naming {
                            Icon::Close
                        } else {
                            Icon::Plus
                        },
                        if self.scripts.naming {
                            "Don't make a script"
                        } else {
                            "New script: type its name, then Enter; it opens in the editor"
                        },
                        true,
                        t,
                        cx.listener(|this, _, window, cx| {
                            if this.scripts.naming {
                                this.scripts.naming = false;
                                if let Some((f, _)) = &this.scripts.name {
                                    f.update(cx, |f, cx| f.set_text("", cx));
                                }
                                cx.notify();
                            } else {
                                this.start_script(window, cx);
                            }
                        }),
                    )),
            );
        let body = match &self.scripts.found {
            None => div().text_color(t.muted).child("Looking for scripts…"),
            Some(Err(e)) => div().text_color(t.danger).child(e.clone()),
            Some(Ok(v)) if v.is_empty() => div().text_color(t.muted).child("None found yet."),
            Some(Ok(v)) => div()
                .flex()
                .flex_col()
                .children(v.iter().enumerate().map(|(i, s)| {
                    let waiting = self.scripts.waiting.as_deref() == Some(s.path.as_str());
                    let key = p.script_keys.get(&s.path).map(|k| keys::shown(k));
                    let (at, edit) = (s.path.clone(), s.path.clone());
                    row()
                        .id(("script-row", i))
                        .tooltip({
                            let tip = SharedString::from(shown(&s.path));
                            move |_, cx| crate::widgets::Tip::view(tip.clone(), cx)
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(s.full_name())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(t.muted)
                                        .truncate()
                                        .child(s.about.clone()),
                                ),
                        )
                        // Its shortcut, clicked to change it; without one, a button to give it one.
                        .map(|d| {
                            let listen = cx
                                .listener(move |this, _, _, cx| this.listen_script(at.clone(), cx));
                            match (waiting, key) {
                                (true, _) => d.child(word_button(
                                    ("script-key", i),
                                    None,
                                    "Press a key…",
                                    true,
                                    t,
                                    listen,
                                )),
                                (false, Some(k)) => d.child(word_button(
                                    ("script-key", i),
                                    None,
                                    k,
                                    false,
                                    t,
                                    listen,
                                )),
                                (false, None) => d.child(icon_button(
                                    ("script-key", i),
                                    Icon::Keyboard,
                                    "Add a shortcut: press this, then the key",
                                    true,
                                    t,
                                    listen,
                                )),
                            }
                        })
                        .child(icon_button(
                            ("script-edit", i),
                            Icon::Edit,
                            format!("View and edit {}", s.name),
                            true,
                            t,
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(SettingsEvent::Edit(edit.clone()))
                            }),
                        ))
                })),
        };
        list.child(body)
            .child(self.rules_part(cx))
            .into_any_element()
    }
}
