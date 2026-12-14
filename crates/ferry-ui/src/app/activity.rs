//! The activity bar down the left edge.

use super::*;

impl Ferry {
    /// Marks the panel just opened as the activity bar's `tool`.
    pub(super) fn tool(&mut self, tool: &'static str) {
        if let Some(p) = &mut self.panel {
            p.tool = tool;
        }
    }

    /// The activity bar's tool shown now: Settings (at Backups or History, which have buttons
    /// of their own), a panel's, or the files.
    pub(super) fn tool_on(&self, cx: &gpui::App) -> &'static str {
        use crate::settings::SettingsAt;
        if let Some((s, _)) = &self.settings {
            return match s.read(cx).at() {
                Some(SettingsAt::Backups) => "backups",
                Some(SettingsAt::History) => "history",
                _ => "settings",
            };
        }
        match &self.panel {
            Some(p) if !p.tool.is_empty() => p.tool,
            _ if self.dev_on && self.sidebar_on => "developer",
            _ => "files",
        }
    }

    /// The bar down the window's left edge, as in VS Code: the files (again to show or hide the
    /// sidebar), Developer and the commands at the top; backups, history and settings at the
    /// bottom (the first two are tabs of Settings).
    pub(super) fn activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let on = self.tool_on(cx);
        // The sidebar hidden: neither Files nor Developer is lit, as neither is shown.
        let lit = if on == "files" && !self.sidebar_on {
            ""
        } else {
            on
        };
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
                if on == "files" && self.sidebar_on {
                    format!("Hide the file browser ({})", k("⇧⌘1", "Ctrl+Shift+1"))
                } else {
                    format!("File browser ({})", k("⇧⌘1", "Ctrl+Shift+1"))
                },
                lit == "files",
                Box::new(|this, window, cx| this.toggle_sidebar(&ToggleSidebar, window, cx)),
                cx,
            ))
            .child(button(
                "act-dev",
                Icon::Code,
                if on == "developer" {
                    format!("Hide Developer ({})", k("⇧⌘2", "Ctrl+Shift+2"))
                } else {
                    format!("Developer ({})", k("⇧⌘2", "Ctrl+Shift+2"))
                },
                lit == "developer",
                Box::new(|this, _, cx| this.open_developer(cx)),
                cx,
            ))
            .child(button(
                "act-palette",
                Icon::Search,
                format!("Command palette ({})", k("⇧⌘P", "Ctrl+Shift+P")),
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
                Box::new(|this, window, cx| {
                    if this.tool_on(cx) == "backups" {
                        this.close_settings(window, cx)
                    } else {
                        this.open_settings_at(
                            Some(crate::settings::SettingsAt::Backups),
                            window,
                            cx,
                        )
                    }
                }),
                cx,
            ))
            .child(button(
                "act-history",
                Icon::History,
                "History: undo a rename, new folder, delete, copy or move".into(),
                on == "history",
                Box::new(|this, window, cx| {
                    if this.tool_on(cx) == "history" {
                        this.close_settings(window, cx)
                    } else {
                        this.open_settings_at(
                            Some(crate::settings::SettingsAt::History),
                            window,
                            cx,
                        )
                    }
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
