//! The sidebar: favourites, the computer's places, disks, devices, servers, workspaces, sync pairs.

use super::*;

mod devices;
mod places;
mod saved;
mod servers;
mod tabs;
mod tree;

impl Ferry {
    pub(super) fn go(
        &mut self,
        src: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.active_pane();
        pane.update(cx, |p, cx| p.go(&src, path, cx));
        pane.read(cx).focus(window);
    }

    /// Where `last` keeps a side's folder on a phone or server: the side, and the device's kind
    /// and name, which stay the same across connections.
    pub(super) fn last_key(&self, pane: &Entity<Pane>, src: &str) -> Option<String> {
        let side = self.side_of(pane)?;
        let place = self.place_key(src);
        (!place.is_empty()).then(|| format!("{side}|{place}"))
    }

    /// Shows a phone or server in the active pane: the folder this side was last in there, or
    /// `home` (also when that folder has gone).
    pub(super) fn go_device(&mut self, src: &str, home: String, cx: &mut Context<Self>) {
        let pane = self.active_pane();
        let last = self
            .last_key(&pane, src)
            .and_then(|k| self.last.get(&k).cloned());
        pane.update(cx, |p, cx| match last {
            Some(path) if path != home => p.go_or(src, path, home, cx),
            _ => p.go(src, home, cx),
        });
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut side = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .w_full()
            .flex_none()
            .h_full()
            .bg(t.side)
            .pb_2()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(36.))
                    .child(icon_button(
                        "split",
                        Icon::Split,
                        if self.panes.len() > 1 {
                            "One pane"
                        } else {
                            "Two panes side by side"
                        },
                        true,
                        t,
                        cx.listener(|this, _, window, cx| this.toggle_split(window, cx)),
                    ))
                    .child(div().flex_1())
                    .child(icon_button(
                        "palette",
                        Icon::Search,
                        format!(
                            "Commands and places ({})",
                            crate::pane::keys("⌘K", "Ctrl+K")
                        ),
                        true,
                        t,
                        cx.listener(|this, _, window, cx| this.open_palette(window, cx)),
                    ))
                    .child(icon_button(
                        "look",
                        Icon::Refresh,
                        "Look for devices and disks again",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            let st = this.st.clone();
                            cx.spawn(async move |this, cx| {
                                let found = cx
                                    .background_executor()
                                    .spawn(async move {
                                        (connect::look(&st), connect::connections(&st))
                                    })
                                    .await;
                                let _ =
                                    this.update(cx, |this, cx| this.found(found.0, found.1, cx));
                            })
                            .detach();
                        }),
                    )),
            );
        let mut buttons: HashMap<&str, gpui::AnyElement> = HashMap::from([
            (
                "tabs",
                icon_button(
                    "side-new-tab",
                    Icon::Plus,
                    format!("New tab ({})", crate::pane::keys("⌘T", "Ctrl+T")),
                    true,
                    t,
                    cx.listener(|this, _, window, cx| this.open_tab(None, window, cx)),
                )
                .into_any_element(),
            ),
            (
                "workspaces",
                icon_button(
                    "ws-save",
                    Icon::Plus,
                    "Save these tabs as a workspace",
                    true,
                    t,
                    cx.listener(|this, _, window, cx| this.ask_workspace_name(window, cx)),
                )
                .into_any_element(),
            ),
            (
                "devices",
                icon_button(
                    "wifi",
                    Icon::Plus,
                    "Connect a phone over Wi-Fi",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.open_wifi(cx)),
                )
                .into_any_element(),
            ),
            (
                "servers",
                icon_button(
                    "add-server",
                    Icon::Plus,
                    "Add a server: SFTP, SMB share, WebDAV, FTP, S3, Everything or fsd",
                    true,
                    t,
                    cx.listener(|this, _, window, cx| this.open_form(None, None, window, cx)),
                )
                .into_any_element(),
            ),
        ]);
        let mut bodies = HashMap::from([
            ("favs", self.favs_section(cx)),
            ("workspaces", self.workspaces_section(cx)),
            ("pairs", self.pairs_section(cx)),
            ("mac", self.mac_section(cx)),
            ("devices", self.devices_section(cx)),
            ("servers", self.servers_section(cx)),
            ("tabs", self.tabs_section(cx)),
        ]);
        let prefs = prefs(cx);
        for key in section_order(&prefs.side_order) {
            // Hidden from the headings' menu; Favourites and Sync pairs show once there are some.
            let empty = match key {
                "favs" => self.favs.is_empty(),
                "pairs" => self.pairs.is_empty(),
                _ => false,
            };
            if prefs.side_hidden.contains(key) || empty {
                continue;
            }
            let folded = prefs.side_folded.contains(key);
            side = side.child(self.section_head(key, folded, buttons.remove(key), cx));
            if let Some(body) = bodies.remove(key).filter(|_| !folded) {
                side = side.child(body);
            }
        }
        side.children(self.side_menu(cx))
            .children(self.place_menu(cx))
    }

    /// A section's heading: its name, which folds the section away, and its buttons. Dragged
    /// onto another heading it goes there; right-clicked, it gives the sections' menu.
    fn section_head(
        &self,
        key: &'static str,
        folded: bool,
        buttons: Option<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let title: SharedString = SECTIONS
            .iter()
            .find(|s| s.0 == key)
            .map_or("", |s| s.1)
            .into();
        let tip = if folded {
            "Show this section"
        } else {
            "Fold this section away"
        };
        div()
            .id((
                "section",
                SECTIONS.iter().position(|s| s.0 == key).unwrap_or(0),
            ))
            .flex()
            .flex_row()
            .items_center()
            .pr_1()
            .child(
                div()
                    .id((
                        "fold",
                        SECTIONS.iter().position(|s| s.0 == key).unwrap_or(0),
                    ))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .pl_2()
                    .pt_4()
                    .pb_1()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .child(crate::widgets::sized_icon(
                        if folded {
                            Icon::Forward
                        } else {
                            Icon::ChevDown
                        },
                        12.,
                        t.subtle,
                    ))
                    .child(div().truncate().child(title.clone()))
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let mut p = prefs(cx);
                        if !p.side_folded.remove(key) {
                            p.side_folded.insert(key.to_string());
                            if key == "workspaces" {
                                this.cancel_workspace_name(window, cx);
                            }
                        }
                        cx.set_global(p);
                        this.remember(cx);
                        cx.notify();
                    })),
            )
            .children(buttons)
            .on_drag(
                DraggedSection(key, title),
                |d: &DraggedSection, _, _, cx| cx.new(|_| d.clone()),
            )
            .drag_over::<DraggedSection>(move |s, _, _, cx| {
                s.border_t_2().border_color(theme(cx).accent)
            })
            .on_drop(cx.listener(move |this, d: &DraggedSection, _, cx| {
                let mut p = prefs(cx);
                p.side_order = moved_section(&section_order(&p.side_order), d.0, key)
                    .into_iter()
                    .map(String::from)
                    .collect();
                cx.set_global(p);
                this.remember(cx);
                cx.notify();
            }))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    this.side_menu = Some(ev.position);
                    cx.notify();
                }),
            )
    }

    /// The headings' menu: ✓ beside each section shown, and Show all sections.
    fn side_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.side_menu?;
        let t = theme(cx);
        let hidden = prefs(cx).side_hidden;
        let mut m = crate::widgets::menu_box(t);
        for (i, (key, title)) in SECTIONS.iter().enumerate() {
            let key = *key;
            m = m.child(crate::widgets::menu_item(
                ("side-sec", i),
                if hidden.contains(key) {
                    Icon::Blank
                } else {
                    Icon::Check
                },
                *title,
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    let mut p = prefs(cx);
                    if !p.side_hidden.remove(key) {
                        p.side_hidden.insert(key.to_string());
                        if key == "workspaces" {
                            this.cancel_workspace_name(window, cx);
                        }
                    }
                    cx.set_global(p);
                    this.side_menu = None;
                    this.remember(cx);
                    cx.notify();
                }),
            ));
        }
        let follow = prefs(cx).follow_folder;
        m = m
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "side-follow",
                if follow { Icon::Check } else { Icon::Blank },
                "Show the current folder",
                "",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    let mut p = prefs(cx);
                    p.follow_folder = !p.follow_folder;
                    cx.set_global(p);
                    this.side_menu = None;
                    this.remember(cx);
                    this.side_follow(cx);
                    cx.notify();
                }),
            ));
        m = m
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "side-all",
                Icon::Blank,
                "Show all sections",
                "",
                !hidden.is_empty(),
                t,
                cx.listener(|this, _, _, cx| {
                    let mut p = prefs(cx);
                    p.side_hidden.clear();
                    cx.set_global(p);
                    this.side_menu = None;
                    this.remember(cx);
                    cx.notify();
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("side-menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.side_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }
}
