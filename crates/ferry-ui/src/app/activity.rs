//! The activity bar down the left edge.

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
            _ => "files",
        }
    }

    /// The bar down the window's left edge, as in the Tauri app (and VS Code): the files (again
    /// to show or hide the sidebar), Developer and the commands at the top; backups,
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
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(crate::theme::size::r6())
                .when(pressed, |d| d.bg(t.selected))
                .when(!pressed, |d| d.hover(|s| s.bg(t.hover)))
                .child(
                    gpui::svg()
                        .path(i.path())
                        .size(px(18.))
                        .text_color(if pressed { t.accent } else { t.muted }),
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
                    this.dev_on = false;
                    this.panel = None;
                    this.history_on = false;
                    cx.notify();
                }),
                cx,
            ))
            .child(button(
                "act-dev",
                Icon::Code,
                "Developer: databases and scripts".into(),
                on == "developer",
                Box::new(|this, _, cx| this.open_developer(cx)),
                cx,
            ))
            .child(button(
                "act-palette",
                Icon::Search,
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
