//! The Developer view, in the sidebar's place: the kept database connections and the scripts.

use super::*;

impl Ferry {
    /// Shows the Developer view, or the folders again when it's shown.
    pub(super) fn open_developer(&mut self, cx: &mut Context<Self>) {
        if self.dev_on && self.sidebar_on && self.panel.is_none() {
            self.dev_on = false;
        } else {
            self.dev_on = true;
            self.search_on = false;
            self.sidebar_on = true;
            self.history_on = false;
            self.panel = None;
            crate::scripts::find_again(cx);
        }
        cx.notify();
    }

    pub(super) fn developer(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let conns: Vec<(String, String)> = prefs(cx)
            .db_conns
            .iter()
            .map(|s| (s.title(), s.driver.clone()))
            .collect();
        let keys = &crate::settings::prefs_ref(cx).script_keys;
        let scripts: Vec<(String, String, Option<String>)> = crate::scripts::found(cx)
            .iter()
            .map(|s| {
                let key = keys.get(&s.path).map(|k| crate::keys::shown(k));
                (s.name.clone(), s.path.clone(), key)
            })
            .collect();
        let folded = crate::settings::prefs_ref(cx).side_folded.clone();

        let mut v = div()
            .id("developer")
            .size_full()
            .flex()
            .flex_col()
            .bg(t.side)
            .pt_1()
            .pb_2()
            .overflow_y_scroll();

        // Databases: each kept connection connects on a click; right-clicked, it's changed,
        // copied or forgotten.
        let dbs_folded = folded.contains(DBS);
        v = v.child(self.dev_head(
            DBS,
            "Databases",
            dbs_folded,
            true,
            icon_button(
                "dev-db-new",
                Icon::Plus,
                "New database connection",
                true,
                t,
                cx.listener(|this, _, _, cx| this.open_databases(None, cx)),
            ),
            cx,
        ));
        if !dbs_folded {
            if conns.is_empty() {
                v = v.child(hint(
                    "No connections yet: point at Databases and click +.",
                    t,
                ));
            }
            for (i, (title, driver)) in conns.into_iter().enumerate() {
                v = v.child(
                    row(("dev-db", i), Icon::Database, title, Some(driver), t)
                        .when(self.db_menu.is_some_and(|m| m.1 == i), |d| {
                            d.bg(t.selected_idle)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_databases(Some((i, true)), cx)
                        }))
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                this.db_menu = Some((ev.position, i));
                                cx.notify();
                            }),
                        ),
                );
            }
        }

        // Scripts: run on what's picked in the active pane, or tried (changing nothing).
        let scripts_folded = folded.contains(SCRIPTS);
        v = v.child(self.dev_head(
            SCRIPTS,
            "Scripts",
            scripts_folded,
            false,
            icon_button(
                "dev-scripts",
                Icon::Settings,
                "Scripts…: write, change and run scripts",
                true,
                t,
                cx.listener(|this, _, _, cx| this.open_scripts_running(None, cx)),
            ),
            cx,
        ));
        if !scripts_folded {
            if scripts.is_empty() {
                v = v.child(hint("No scripts yet.", t));
            }
            for (n, (name, path, key)) in scripts.into_iter().enumerate() {
                let (run, try_) = (path.clone(), path);
                let r = row(("dev-script", n), Icon::FileText, name, key, t)
                    .tooltip(|_, cx| crate::widgets::Tip::view("Run on what's picked".into(), cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_scripts_running(Some((run.clone(), false)), cx)
                    }));
                v = v.child(super::sidebar::row_buttons(
                    r,
                    format!("dev-script-{n}"),
                    icon_button(
                        ("dev-try", n),
                        Icon::Eye,
                        "Try script: say what it would do, changing nothing",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.open_scripts_running(Some((try_.clone(), true)), cx)
                        }),
                    ),
                    t,
                ));
            }
        }
        crate::scrollbar::div(v.children(self.db_menu(cx))).into_any_element()
    }

    /// A section's heading, as the folders' sidebar has them: its name folds it away, and its
    /// button shows while the pointer is over it.
    fn dev_head(
        &self,
        key: &'static str,
        title: &'static str,
        folded: bool,
        first: bool,
        button: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let group = SharedString::from(format!("dev-head-{key}"));
        div()
            .flex()
            .flex_row()
            .items_center()
            .mx(px(super::sidebar::SIDE_MX))
            .when(!first, |d| d.mt_1().border_t_1().border_color(t.line))
            .group(group.clone())
            .child(
                super::sidebar::fold_title(SharedString::from(key), title.into(), folded, t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut p = prefs(cx);
                        if !p.side_folded.remove(key) {
                            p.side_folded.insert(key.to_string());
                        }
                        cx.set_global(p);
                        this.remember(cx);
                        cx.notify();
                    })),
            )
            .child(super::sidebar::on_hover(group, button))
    }

    /// A kept connection's menu: Connect, Change, Duplicate and Forget.
    fn db_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, i) = self.db_menu?;
        let t = theme(cx);
        let item = |id: &'static str,
                    ic: Icon,
                    label: &'static str,
                    cx: &mut Context<Self>,
                    f: fn(&mut Self, usize, &mut Context<Self>)| {
            crate::widgets::menu_item(
                id,
                ic,
                label,
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.db_menu = None;
                    f(this, i, cx);
                    cx.notify();
                }),
            )
        };
        let m = crate::widgets::menu_box(t)
            .child(item(
                "dev-db-connect",
                Icon::Plug,
                "Connect",
                cx,
                |this, i, cx| this.open_databases(Some((i, true)), cx),
            ))
            .child(item(
                "dev-db-edit",
                Icon::Edit,
                "Change…",
                cx,
                |this, i, cx| this.open_databases(Some((i, false)), cx),
            ))
            .child(item(
                "dev-db-dup",
                Icon::Copy,
                "Duplicate",
                cx,
                |this, i, cx| this.duplicate_db(i, cx),
            ))
            .child(crate::widgets::separator(t))
            .child(item(
                "dev-db-forget",
                Icon::Trash,
                "Forget…",
                cx,
                |this, i, _| this.db_forgetting = Some(i),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("dev-db-menu").occlude().on_mouse_down_out(cx.listener(
                        |this, _, _, cx| {
                            this.db_menu = None;
                            cx.notify();
                        },
                    )),
                ),
            )
            .with_priority(1),
        )
    }

    /// Keeps the database connections `list`, in the settings and in the database panel when
    /// it's shown.
    fn keep_dbs(&mut self, list: Vec<crate::db::connect::Saved>, cx: &mut Context<Self>) {
        let mut p = prefs(cx);
        p.db_conns = list;
        cx.set_global(p);
        self.remember(cx);
    }

    /// A copy of kept connection `i`, after it, shown in the database panel to change.
    fn duplicate_db(&mut self, i: usize, cx: &mut Context<Self>) {
        let mut list = prefs(cx).db_conns;
        if crate::db::connect::duplicate_in(&mut list, i) {
            self.keep_dbs(list, cx);
            self.open_databases(Some((i + 1, false)), cx);
        }
    }

    /// Forgets kept connection `i` and, when no other connection uses it, its password.
    fn forget_db(&mut self, i: usize, cx: &mut Context<Self>) {
        let mut list = prefs(cx).db_conns;
        if crate::db::connect::forget_in(&mut list, i, cx).is_none() {
            return;
        }
        self.keep_dbs(list.clone(), cx);
        let shown = self
            .panel
            .as_ref()
            .and_then(|p| p.view().downcast::<crate::db::connect::ConnectView>().ok());
        if let Some(v) = shown {
            v.update(cx, |v, cx| v.forgot(i, list, cx));
        }
        cx.notify();
    }

    /// The question under the panes while a connection waits to be forgotten.
    pub(super) fn confirm_forget_db(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let i = self.db_forgetting?;
        let title = prefs(cx).db_conns.get(i)?.title();
        let t = theme(cx);
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_1p5()
                .border_t_1()
                .border_color(t.line)
                .child(div().flex_1().truncate().child(format!(
                    "Forget the connection “{title}”? Its saved password is deleted too, unless another connection uses it."
                )))
                .child(word_button(
                    "forget-db-yes",
                    Some(Icon::Trash),
                    "Forget",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.db_forgetting = None;
                        this.forget_db(i, cx)
                    }),
                ))
                .child(word_button(
                    "forget-db-no",
                    None,
                    "Cancel",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.db_forgetting = None;
                        cx.notify();
                    }),
                )),
        )
    }
}

/// The sections' keys among the sidebar's folded ones.
const DBS: &str = "dev-databases";
const SCRIPTS: &str = "dev-scripts";

fn hint(text: &'static str, t: Theme) -> impl IntoElement {
    div()
        .pl(super::sidebar::side_note_pl())
        .pr_3()
        .py_1()
        .text_xs()
        .text_color(t.subtle)
        .child(text)
}

/// A row: its icon, name and, quieter at its end, a note (a driver, a shortcut).
fn row(
    id: impl Into<gpui::ElementId>,
    i: Icon,
    name: String,
    note: Option<String>,
    t: Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .mx(px(super::sidebar::SIDE_MX))
        .pl(super::sidebar::side_icon_pl(0))
        .pr_2()
        .h(px(crate::theme::size::row()))
        .rounded(crate::theme::size::r8())
        .hover(|s| s.bg(t.hover))
        .active(|s| s.bg(t.hover_strong))
        .cursor_pointer()
        .child(icon(i, t.subtle))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .children(note.map(|n| div().flex_none().text_xs().text_color(t.subtle).child(n)))
}
