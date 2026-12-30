//! Settings > Keyboard: each command's keys, changed by pressing the new one (`crate::keys`); a
//! command can be given more keys besides.

use super::*;
use crate::keys::{self, COMMANDS};
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;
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
    /// A command's context being changed: the command, and the field it's typed in.
    context_edit: Option<(&'static str, gpui::Entity<TextField>, gpui::Subscription)>,
    /// That field gets the keyboard when next drawn.
    focus_context: bool,
    /// The Keys and Context columns' widths while dragged, before they're kept in the prefs.
    cols: Option<[f32; 2]>,
    /// A column's left edge being dragged: which (0 Keys, 1 Context), where the pointer started,
    /// and the column's width then.
    resizing: Option<(usize, f32, f32)>,
    /// The row under the pointer, whose keys grow a button to remove them.
    hot_row: crate::widgets::Hot,
}

/// A Keys or Context column's left edge being dragged (`Keyboard::resizing` says which).
struct KeyColResize;

impl SettingsView {
    /// Gives the box that finds commands the keyboard, once it's drawn.
    pub(super) fn focus_key_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.keyboard.focus_query)
            && let Some((f, _)) = &self.keyboard.query
        {
            window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
        }
        if std::mem::take(&mut self.keyboard.focus_context)
            && let Some((_, f, _)) = &self.keyboard.context_edit
        {
            window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
        }
    }

    /// Starts changing command `id`'s context: a field over it, its context chosen to type over.
    fn edit_context(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some(c) = COMMANDS.iter().find(|c| c.id == id) else {
            return;
        };
        let text = keys::context_of(&prefs(cx), c);
        let field = cx.new(|cx| {
            let mut f = TextField::new(&text, 0..text.len(), cx);
            f.set_in_row();
            f
        });
        let sub = cx.subscribe(&field, move |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(w) => this.set_context(id, w.trim().to_string(), cx),
            FieldEvent::Cancel => {
                this.keyboard.context_edit = None;
                this.note = None;
                cx.notify();
            }
            FieldEvent::Changed(_) => {}
        });
        self.keyboard.context_edit = Some((id, field, sub));
        self.keyboard.focus_context = true;
        self.note = Some((
            "Where its keys work, as key contexts: Pane, Editor, !TextField, && and ||. Enter \
             keeps it, Escape leaves it; empty puts its own back."
                .into(),
            false,
        ));
        cx.notify();
    }

    /// Gives command `id` context `ctx`, for all of its keys; empty, or its own, puts its own back. One
    /// GPUI can't read is said, and left to be put right.
    fn set_context(&mut self, id: &'static str, ctx: String, cx: &mut Context<Self>) {
        let Some(c) = COMMANDS.iter().find(|c| c.id == id) else {
            return;
        };
        let own = keys::own_context(c);
        if !ctx.is_empty()
            && ctx != own
            && let Err(e) = keys::check_context(&ctx)
        {
            self.note = Some((format!("Ferry can't read that context: {e}"), true));
            cx.notify();
            return;
        }
        self.set(
            move |p| {
                if ctx.is_empty() || ctx == own {
                    p.key_context.remove(id);
                } else {
                    p.key_context.insert(id.to_string(), ctx);
                }
            },
            cx,
        );
        self.keyboard.context_edit = None;
        self.note = None;
        self.bind_keys(cx);
        cx.notify();
    }

    /// The Keys and Context columns' widths: as being dragged, else as kept.
    fn key_cols(&self, p: &Prefs) -> [f32; 2] {
        self.keyboard
            .cols
            .or(p.key_cols)
            .unwrap_or([KEYS_W, CONTEXT_W])
    }

    /// The column heads, above the list (which scrolls under them). The Keys and Context columns'
    /// left edges, dragged, make them wider or narrower.
    fn key_heads(&self, [keys_w, context_w]: [f32; 2], cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let dragging = self.keyboard.resizing.map(|r| r.0);
        let grip = |n: usize, w: f32| {
            let group = SharedString::from(format!("key-grip-{n}"));
            div()
                .id(("key-grip", n))
                .absolute()
                // In the gap before the column.
                .left(px(-7.))
                .top_0()
                .h_full()
                .w(px(6.))
                .cursor(gpui::CursorStyle::ResizeColumn)
                .group(group.clone())
                .child(
                    div()
                        .absolute()
                        .left(px(2.5))
                        .top(px(3.))
                        .bottom(px(3.))
                        .w(px(1.))
                        .bg(if dragging == Some(n) {
                            t.accent
                        } else {
                            t.line
                        })
                        .group_hover(group, |s| s.bg(t.accent)),
                )
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, _| {
                        this.keyboard.resizing = Some((n, f32::from(ev.position.x), w));
                    }),
                )
                .on_drag(KeyColResize, |_, _, _, cx| cx.new(|_| gpui::Empty))
        };
        let keys_grip = grip(0, keys_w);
        let context_grip = grip(1, context_w);
        div()
            .flex_none()
            .flex()
            .flex_row()
            .gap_2()
            .py_1()
            .border_b_1()
            .border_color(t.line)
            .text_xs()
            .text_color(t.muted)
            .child(div().flex_1().min_w_0().child("Command"))
            .child(
                div()
                    .relative()
                    .w(px(keys_w))
                    .flex_none()
                    .child("Keys")
                    .child(keys_grip),
            )
            .child(
                div()
                    .relative()
                    .w(px(context_w))
                    .flex_none()
                    .child("Context")
                    .child(context_grip),
            )
            // Over the change button.
            .child(div().w(px(24.)).flex_none())
    }

    /// A column dragged and let go: its width is kept.
    fn end_key_resize(&mut self, cx: &mut Context<Self>) {
        if self.keyboard.resizing.take().is_some() {
            if let Some(cols) = self.keyboard.cols.take() {
                self.set(move |p| p.key_cols = Some(cols), cx);
            }
            cx.notify();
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
            let ctx = COMMANDS
                .iter()
                .find(|c| c.id == id)
                .map(|c| main_context(&p, c));
            // Another command has it, where this one works: it's taken from that one, its own
            // key or one given it, which is left without it.
            let taken = COMMANDS.iter().find(|c| {
                c.id != id && Some(main_context(&p, c)) == ctx && keys_of(&p, c.id).contains(&key)
            });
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

    /// Takes `key` off command `id`: one of its own, or of those added.
    fn drop_key(&mut self, id: &'static str, key: String, cx: &mut Context<Self>) {
        self.set(move |p| take_key(p, id, &key), cx);
        self.bind_keys(cx);
    }

    fn bind_keys(&self, cx: &mut Context<Self>) {
        let p = prefs(cx);
        keys::bind_all(&p, cx);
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
    pub(super) fn reset_all_keys(&mut self, cx: &mut Context<Self>) {
        self.set(
            |p| {
                p.keys.clear();
                p.more_keys.clear();
                p.key_context.clear();
            },
            cx,
        );
        self.bind_keys(cx);
        self.note = Some((
            "Every command has its own keys again, where they work as they come.".into(),
            false,
        ));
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
            .filter(|(_, c)| !keys::retired(&p, c))
            .filter(|(_, c)| {
                let shown: Vec<String> = keys_of(&p, c.id).iter().map(|k| keys::shown(k)).collect();
                shows(
                    &format!("{} {}", c.what, keys::context_of(&p, c)),
                    &shown.join(" "),
                )
            })
            .collect();
        let code = crate::theme::code_font(cx);
        let [keys_w, context_w] = self.key_cols(&p);
        let heads = (!commands.is_empty()).then(|| self.key_heads([keys_w, context_w], cx));
        // Keys that are the same everywhere, not commands to change: found by the box too.
        let fixed: Vec<(&str, &str, String)> = [
            ("Browse dialog", "Type a path from its start", "/ or ~"),
            ("Browse dialog", "Pick the one above or below", "↑ or ↓"),
            ("Browse dialog", "Open or pick", "Enter"),
            ("Browse dialog", "Go to a name", "Type its first letters"),
            ("Menus and dialogs", "Close", "Esc"),
            ("Forms", "The next field", "Tab"),
        ]
        .into_iter()
        .map(|(place, what, key)| (place, what, key.to_string()))
        .filter(|(place, what, key)| shows(&format!("{place} {what}"), key))
        .collect();
        let none = commands.is_empty() && fixed.is_empty();
        // The box and the column heads stay on top; only the list under them scrolls.
        div()
            .size_full()
            .pt_4()
            .px_4()
            .flex()
            .flex_col()
            .on_drag_move(cx.listener(
                |this, ev: &gpui::DragMoveEvent<KeyColResize>, _, cx| {
                    if let Some((n, x0, w0)) = this.keyboard.resizing {
                        let mut cols = this.key_cols(&prefs(cx));
                        let min = [80., 120.][n];
                        cols[n] = (w0 + x0 - f32::from(ev.event.position.x)).clamp(min, 600.);
                        this.keyboard.cols = Some(cols);
                        cx.notify();
                    }
                },
            ))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_key_resize(cx)),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_key_resize(cx)),
            )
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
                        "Reset all shortcuts: every command gets its own keys back, where they work as they come",
                        !p.keys.is_empty() || !p.more_keys.is_empty() || !p.key_context.is_empty(),
                        t,
                        cx.listener(|this, _, _, cx| this.reset_all_keys(cx)),
                    )),
            )
            .children(heads)
            .child(
                div()
                    .id("keys-list")
                    .flex_1()
                    .min_h_0()
                    .pb_4()
                    .overflow_y_scroll().wheel_on_axis()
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
                let group = SharedString::from(format!("key-row-{i}"));
                let row_id = gpui::ElementId::from(("key-row", i));
                let row_hot = self.keyboard.hot_row.is(&row_id);
                // Each key, grown to hold a button that removes it while its row is pointed at
                // (GPUI can't add the button on a hover style alone, so the view follows the
                // pointer).
                let cap = |j: usize, k: String, fg, cx: &mut Context<Self>| {
                    key_cap(keys::shown(&k), fg, t).when(row_hot, |d| {
                        d.pr_0().child(icon_button(
                            SharedString::from(format!("key-drop-{i}-{j}")),
                            Icon::Close,
                            "Remove this key",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.drop_key(id, k.clone(), cx)),
                        ))
                    })
                };
                div()
                    .id(row_id.clone())
                    .group(group.clone())
                    .hover(|s| s.bg(t.hover))
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        if this.keyboard.hot_row.follow(row_id.clone(), *on) {
                            cx.notify()
                        }
                    }))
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
                    .child(
                        div()
                            .w(px(keys_w))
                            .flex_none()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .map(|d| {
                        if changing {
                            d.child(div().text_color(t.accent).child("Press a key…"))
                        } else if own.is_empty() {
                            d.child(key_cap("None", t.muted, t))
                        } else {
                            let fg = if p.keys.contains_key(id) { t.accent } else { t.text };
                            d.children(
                                own.into_iter()
                                    .enumerate()
                                    .map(|(j, k)| cap(j, k, fg, cx))
                                    .collect::<Vec<_>>(),
                            )
                        }
                    })
                    .children(
                        more.into_iter()
                            .enumerate()
                            .map(|(j, k)| cap(1000 + j, k, t.accent, cx))
                            .collect::<Vec<_>>(),
                    )
                    .when(adding, |d| {
                        d.child(div().text_color(t.accent).child("Press a key…"))
                    }),
                    )
                    // Where its keys work, as GPUI's key contexts say it; the whole of it on hover.
                    .child({
                        let ctx = keys::context_of(&p, c);
                        let editing = self
                            .keyboard
                            .context_edit
                            .as_ref()
                            .filter(|e| e.0 == id)
                            .map(|e| e.1.clone());
                        let cell = div()
                            .w(px(context_w))
                            .flex_none()
                            .min_w_0()
                            .font_family(code.clone())
                            .text_xs();
                        match editing {
                            Some(field) => cell.flex().child(crate::text_field::in_row(field)).into_any_element(),
                            None => {
                                let tip: SharedString =
                                    format!("{ctx}\n\nClick to change where its keys work").into();
                                let hot_id = gpui::ElementId::from(("key-context", i));
                                cell.id(hot_id.clone())
                                    .truncate()
                                    .cursor_pointer()
                                    .text_color(
                                        if p.key_context.contains_key(id) || self.hot.is(&hot_id) {
                                            t.accent
                                        } else {
                                            t.subtle
                                        },
                                    )
                                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                                        this.hover(hot_id.clone(), *on, cx)
                                    }))
                                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.edit_context(id, cx)),
                                    )
                                    .child(ctx)
                                    .into_any_element()
                            }
                        }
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
                        .hover(|s| s.bg(t.hover))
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
            .child(item(
                "key-m-reset",
                Icon::Restore,
                "Put its own key back, and only that",
                changed,
                cx,
                |this, id, cx| this.set_key(id, None, cx),
            ))
            .child(crate::widgets::separator(t))
            .child(item(
                "key-m-context",
                Icon::Edit,
                "Change where its keys work…",
                true,
                cx,
                |this, id, cx| this.edit_context(id, cx),
            ))
            .child(item(
                "key-m-context-reset",
                Icon::Restore,
                "Put its own context back",
                p.key_context.contains_key(id),
                cx,
                |this, id, cx| this.set_context(id, String::new(), cx),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("key-menu")
                        .role(gpui::Role::Menu)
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

/// The Keys and Context columns' widths as they come.
const KEYS_W: f32 = 200.0;
const CONTEXT_W: f32 = 300.0;

/// Where `c`'s own key works, as `p` has it: the context given it, else its own.
fn main_context(p: &Prefs, c: &keys::Command) -> String {
    p.key_context
        .get(c.id)
        .cloned()
        .unwrap_or_else(|| c.context.to_string())
}

/// A key, as on a keycap: its words in a box, in `fg`.
/// A key as a cap: as tall as the button that removes it, so a row doesn't grow when its keys
/// show that button.
fn key_cap(words: impl Into<SharedString>, fg: gpui::Rgba, t: crate::theme::Theme) -> gpui::Div {
    div()
        .min_h(px(crate::theme::size::CTL_SM))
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
