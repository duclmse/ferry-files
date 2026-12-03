//! The Developer view, in the sidebar's place: the kept database connections, the scripts and
//! the active pane's terminal.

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
        let term_on = self.active_pane().read(cx).terminal_on();

        let mut v = div()
            .id("developer")
            .size_full()
            .flex()
            .flex_col()
            .bg(t.side)
            .pb_2()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .px_3()
                    .h(px(36.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Developer"),
            );

        // Databases: each kept connection connects on a click; the pencil shows it to change.
        v = v.child(head(
            "Databases",
            icon_button(
                "dev-db-new",
                Icon::Plus,
                "New database connection",
                true,
                t,
                cx.listener(|this, _, _, cx| this.open_databases(None, cx)),
            ),
            t,
        ));
        if conns.is_empty() {
            v = v.child(hint("No connections kept yet.", t));
        }
        for (i, (title, driver)) in conns.into_iter().enumerate() {
            v = v.child(
                row(("dev-db", i), Icon::Database, title, Some(driver), t)
                    .tooltip(|_, cx| crate::widgets::Tip::view("Connect".into(), cx))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.open_databases(Some((i, true)), cx)),
                    )
                    .child(icon_button(
                        ("dev-db-edit", i),
                        Icon::Edit,
                        "Change this connection",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_databases(Some((i, false)), cx)
                        }),
                    )),
            );
        }

        // Scripts: run on what's picked in the active pane, or tried (changing nothing).
        v = v.child(head(
            "Scripts",
            icon_button(
                "dev-scripts",
                Icon::Settings,
                "Scripts…: write, change and run scripts",
                true,
                t,
                cx.listener(|this, _, _, cx| this.open_scripts_running(None, cx)),
            ),
            t,
        ));
        if scripts.is_empty() {
            v = v.child(hint("No scripts yet.", t));
        }
        for (n, (name, path, key)) in scripts.into_iter().enumerate() {
            let (run, try_) = (path.clone(), path);
            v = v.child(
                row(("dev-script", n), Icon::FileText, name, key, t)
                    .tooltip(|_, cx| crate::widgets::Tip::view("Run on what's picked".into(), cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_scripts_running(Some((run.clone(), false)), cx)
                    }))
                    .child(icon_button(
                        ("dev-try", n),
                        Icon::Eye,
                        "Try script: say what it would do, changing nothing",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_scripts_running(Some((try_.clone(), true)), cx)
                        }),
                    )),
            );
        }

        // The terminal: the active pane's, in its folder.
        v = v.child(head("Terminal", div(), t)).child(
            row(
                "dev-term",
                Icon::Terminal,
                if term_on {
                    "Hide the terminal".into()
                } else {
                    "Show the terminal".into()
                },
                Some(crate::pane::keys("⌃`", "Ctrl+`").to_string()),
                t,
            )
            .when(term_on, |d| d.bg(t.selected_idle))
            .on_click(cx.listener(|this, _, window, cx| {
                this.active_pane()
                    .update(cx, |p, cx| p.toggle_terminal_now(window, cx));
                cx.notify();
            })),
        );
        v.into_any_element()
    }
}

/// A section's heading, with its button at the end.
fn head(title: &'static str, button: impl IntoElement, t: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .pl_3()
        .pr_1()
        .pt_3()
        .pb_1()
        .child(
            div()
                .flex_1()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.muted)
                .child(title),
        )
        .child(button)
}

fn hint(text: &'static str, t: Theme) -> impl IntoElement {
    div()
        .px_3()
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
        .gap_2()
        .mx_1p5()
        .pl_2()
        .pr_1()
        .h(px(crate::theme::size::CTL_MD))
        .rounded(crate::theme::size::r8())
        .hover(|s| s.bg(t.hover))
        .cursor_pointer()
        .child(icon(i, t.muted))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .children(note.map(|n| div().flex_none().text_xs().text_color(t.subtle).child(n)))
}
