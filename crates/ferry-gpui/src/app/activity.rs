//! The activity bar down the left edge, and Search in the sidebar's place.

use super::*;

impl Ferry {
    /// Marks the panel just opened as the activity bar's `tool`.
    pub(super) fn tool(&mut self, tool: &'static str) {
        if let Some(p) = &mut self.panel {
            p.tool = tool;
        }
    }

    /// The activity bar's tool shown now: a panel's, History, or the files.
    pub(super) fn tool_on(&self) -> &'static str {
        match (&self.panel, self.history_on) {
            _ if self.settings.is_some() => "settings",
            (Some(p), _) if !p.tool.is_empty() => p.tool,
            (_, true) => "history",
            _ if self.dev_on && self.sidebar_on => "developer",
            _ if self.search_on && self.sidebar_on => "search",
            _ => "files",
        }
    }

    /// Search: anywhere on the computer, with fsd, in the sidebar's place. Again: the folders.
    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_on && self.sidebar_on {
            self.search_on = false;
            cx.notify();
            return;
        }
        if self.search.is_none() {
            let v = cx.new(crate::search::SearchView::new);
            let sub = cx.subscribe_in(
                &v,
                window,
                |this, _, ev: &crate::search::SearchEvent, window, cx| {
                    use crate::search::SearchEvent as E;
                    match ev {
                        E::Close => {
                            this.search_on = false;
                            this.active_pane().read(cx).focus(window);
                        }
                        E::Show { path, dir } => {
                            this.panel = None;
                            this.history_on = false;
                            let pane = this.active_pane();
                            let (path, dir) = (path.clone(), *dir);
                            pane.update(cx, |p, cx| {
                                if dir {
                                    p.go("mac", path, cx)
                                } else {
                                    p.show_file("mac", path, cx)
                                }
                            });
                        }
                        E::OpenTab {
                            query,
                            found,
                            complete,
                        } => {
                            this.panel = None;
                            this.history_on = false;
                            this.open_tab(Some(("mac".into(), places::home())), window, cx);
                            let pane = this.active_pane();
                            let (q, f, c) = (query.clone(), found.clone(), *complete);
                            pane.update(cx, |p, cx| p.show_found(q, f, c, cx));
                        }
                    }
                    cx.notify();
                },
            );
            self.search = Some((v, sub));
        }
        if let Some((v, _)) = &self.search {
            v.update(cx, |v, cx| v.focus_field(cx));
        }
        self.search_on = true;
        self.dev_on = false;
        self.sidebar_on = true;
        cx.notify();
    }

    /// The bar down the window's left edge, as in the Tauri app (and VS Code): the files (again
    /// to show or hide the sidebar), Search, Developer and the commands at the top; backups,
    /// history and settings at the bottom.
    pub(super) fn activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let on = self.tool_on();
        let button = |id: &'static str,
                      i: Icon,
                      tip: String,
                      pressed: bool,
                      f: ToolClick,
                      cx: &mut Context<Self>| {
            let tip: SharedString = tip.into();
            div()
                .id(id)
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .when(pressed, |d| d.bg(t.selected))
                .hover(|s| s.bg(t.hover))
                .border_l_2()
                .border_color(if pressed { t.accent } else { t.side })
                .child(
                    gpui::svg()
                        .path(i.path())
                        .size(px(18.))
                        .text_color(if pressed { t.text } else { t.muted }),
                )
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx)))
        };
        let k = crate::pane::keys;
        div()
            .w(px(crate::theme::size::ACTIVITY))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_2()
            .bg(t.side)
            .border_r_1()
            .border_color(t.line)
            .child(button(
                "act-files",
                Icon::Folder,
                if on == "files" {
                    format!(
                        "{} the sidebar ({})",
                        if self.sidebar_on { "Hide" } else { "Show" },
                        k("⌥⌘S", "Ctrl+Alt+S")
                    )
                } else {
                    "Files".into()
                },
                on == "files",
                Box::new(|this, _, cx| {
                    if this.tool_on() == "files" {
                        this.sidebar_on = !this.sidebar_on;
                    } else {
                        this.sidebar_on = true;
                    }
                    this.search_on = false;
                    this.dev_on = false;
                    this.panel = None;
                    this.history_on = false;
                    cx.notify();
                }),
                cx,
            ))
            .child(button(
                "act-search",
                Icon::Search,
                format!(
                    "Search this computer with fsd ({})",
                    k("⇧⌘F", "Ctrl+Shift+F")
                ),
                on == "search",
                Box::new(|this, window, cx| this.open_search(window, cx)),
                cx,
            ))
            .child(button(
                "act-dev",
                Icon::Code,
                "Developer: databases, scripts and the terminal".into(),
                on == "developer",
                Box::new(|this, _, cx| this.open_developer(cx)),
                cx,
            ))
            .child(button(
                "act-palette",
                Icon::Terminal,
                format!("Commands and places ({})", k("⌘K", "Ctrl+K")),
                false,
                Box::new(|this, window, cx| this.open_palette(window, cx)),
                cx,
            ))
            .child(div().flex_1())
            .child(button(
                "act-backups",
                Icon::Backups,
                "Backups: files kept before they were replaced or deleted".into(),
                on == "backups",
                Box::new(|this, _, cx| this.open_backups(cx)),
                cx,
            ))
            .child(button(
                "act-history",
                Icon::History,
                "History: undo a rename, new folder, delete, copy or move".into(),
                on == "history",
                Box::new(|this, _, cx| {
                    this.panel = None;
                    this.history_on = !this.history_on;
                    cx.notify();
                }),
                cx,
            ))
            .child(button(
                "act-settings",
                Icon::Settings,
                format!("Settings ({})", k("⌘,", "Ctrl+,")),
                on == "settings",
                Box::new(|this, window, cx| this.open_settings(window, cx)),
                cx,
            ))
    }
}
