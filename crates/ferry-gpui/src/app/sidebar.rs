//! The sidebar: favourites, the computer's places, disks, devices, servers, workspaces, sync pairs.

use super::*;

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
        let (here_src, here_path) = {
            let p = self.active_pane();
            let p = p.read(cx);
            (p.src.clone(), p.path.clone())
        };
        let item = |id: SharedString,
                    i: Icon,
                    name: String,
                    src: String,
                    path: String,
                    depth: usize,
                    cx: &mut Context<Self>| {
            let here = here_src == src && here_path == path;
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .mx_1p5()
                .pl(px(8. + depth as f32 * 14.))
                .pr_2()
                .h(px(crate::theme::size::ROW))
                .rounded(crate::theme::size::r8())
                .when(here, |d| d.bg(t.selected))
                .when(!here, |d| {
                    d.hover(|s| s.bg(t.hover)).active(|s| s.bg(t.hover_strong))
                })
                .child(icon(i, if here { t.accent } else { t.muted }))
                .child(div().flex_1().truncate().child(name))
                .on_click(cx.listener(move |this, _, window, cx| {
                    // A phone or server: where this side was last in it.
                    if depth == 0 && src != "mac" {
                        this.go_device(&src, path.clone(), cx);
                        this.active_pane().read(cx).focus(window);
                    } else {
                        this.go(src.clone(), path.clone(), window, cx)
                    }
                }))
        };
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
        let mut favs = div().flex().flex_col();
        for (i, path) in self.favs.iter().enumerate() {
            let gone = path.clone();
            let name = match ferry_core::device::basename(path) {
                "" => path.clone(),
                n => n.to_string(),
            };
            favs = favs.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(item(
                        format!("fav-{i}").into(),
                        Icon::Star,
                        name,
                        "mac".into(),
                        path.clone(),
                        0,
                        cx,
                    )))
                    .child(icon_button(
                        SharedString::from(format!("unfav-{i}")),
                        Icon::Close,
                        "Remove from Favourites",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.favs.retain(|f| *f != gone);
                            this.remember(cx);
                            cx.notify();
                        }),
                    )),
            );
        }
        let mut ws = div().flex().flex_col();
        if let Some((f, _)) = &self.ws_name {
            ws = ws.child(div().px_2().py_1().flex().flex_col().child(f.clone()));
        }
        for (i, w) in self.workspaces.iter().enumerate() {
            let tip: SharedString = format!(
                "Open: {}",
                w.sides
                    .iter()
                    .flatten()
                    .map(|p| ferry_core::device::basename(&p.path).to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .into();
            let gone = w.name.clone();
            ws = ws.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .id(("ws", i))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .mx_1()
                            .px_2()
                            .h(px(26.))
                            .rounded_md()
                            .hover(|s| s.bg(t.hover))
                            .child(icon(Icon::Columns, t.muted))
                            .child(div().flex_1().truncate().child(w.name.clone()))
                            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(w) = this.workspaces.get(i).cloned() {
                                    this.apply(w, window, cx);
                                }
                            })),
                    )
                    .child(icon_button(
                        ("ws-remove", i),
                        Icon::Close,
                        "Remove this workspace",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.workspaces.retain(|x| x.name != gone);
                            this.remember(cx);
                            cx.notify();
                        }),
                    )),
            );
        }
        let mut pairs = div().flex().flex_col();
        for (i, pair) in self.pairs.iter().enumerate() {
            let (p1, p2) = (pair.clone(), pair.clone());
            let how = crate::sync::MODES
                .iter()
                .find(|m| m.0 == pair.mode)
                .map_or("Copy missing", |m| m.1);
            let tip: SharedString = format!(
                "{how}: {} into {}. Click to see what it would do.",
                pair.from_dir, pair.to_dir
            )
            .into();
            pairs = pairs.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .id(("pair", i))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .mx_1()
                            .px_2()
                            .h(px(26.))
                            .rounded_md()
                            .hover(|s| s.bg(t.hover))
                            .child(icon(Icon::Copy, t.muted))
                            .child(div().flex_1().truncate().child(format!(
                                "{} → {}",
                                ferry_core::device::basename(&pair.from_dir),
                                ferry_core::device::basename(&pair.to_dir)
                            )))
                            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.open_pair(p1.clone(), cx)),
                            ),
                    )
                    .child(icon_button(
                        ("unpair", i),
                        Icon::Close,
                        "Remove this sync pair",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.pairs.retain(|x| *x != p2);
                            this.remember(cx);
                            cx.notify();
                        }),
                    )),
            );
        }
        let mut mac = div().flex().flex_col();
        for (i, p) in self.places.iter().enumerate() {
            mac = mac.child(item(
                format!("place-{i}").into(),
                Icon::Folder,
                p.name.clone(),
                "mac".into(),
                p.path.clone(),
                0,
                cx,
            ));
        }
        for (i, (name, path)) in self.devices.drives.iter().enumerate() {
            let ejectable = self.devices.ejectable.contains(path);
            let gone = path.clone();
            mac = mac.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(item(
                        format!("drive-{i}").into(),
                        Icon::Drive,
                        name.clone(),
                        "mac".into(),
                        path.clone(),
                        0,
                        cx,
                    )))
                    .when(ejectable, |d| {
                        d.child(icon_button(
                            SharedString::from(format!("eject-{i}")),
                            Icon::Eject,
                            format!("Eject {name}"),
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.eject(gone.clone(), cx)),
                        ))
                    }),
            );
        }
        let mut devs = div().flex().flex_col();
        let phones = |i: &&Info| matches!(i.transport, "adb" | "mtp" | "iphone");
        for c in self.conns.iter().filter(phones) {
            let id = c.id.clone();
            devs = devs.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(item(
                        format!("dev-{}", c.id).into(),
                        Icon::Phone,
                        format!("{} ({})", c.label, c.transport),
                        c.id.clone(),
                        c.default_dir.clone(),
                        0,
                        cx,
                    )))
                    .child(icon_button(
                        SharedString::from(format!("disconnect-{}", c.id)),
                        Icon::Eject,
                        format!("Disconnect {}", c.label),
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.disconnect(id.clone(), cx)),
                    )),
            );
            for (j, (name, path)) in c.quick_dirs.iter().enumerate() {
                devs = devs.child(item(
                    format!("dev-{}-{j}", c.id).into(),
                    Icon::Folder,
                    name.clone(),
                    c.id.clone(),
                    path.clone(),
                    1,
                    cx,
                ));
            }
        }
        for f in &self.devices.found {
            let busy = self.connecting.contains(&f.usb);
            let (transport, which, serial) =
                (f.transport.to_string(), f.which.clone(), f.serial.clone());
            devs = devs.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .mx_1()
                    .px_2()
                    .h(px(30.))
                    .child(icon(Icon::Phone, t.line))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.muted)
                            .child(format!("{} ({})", f.name, f.transport)),
                    )
                    .child(word_button(
                        SharedString::from(format!("connect-{}", f.usb)),
                        Some(Icon::Plug),
                        if busy { "Connecting…" } else { "Connect" },
                        !busy,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.connect(transport.clone(), which.clone(), serial.clone(), cx)
                        }),
                    )),
            );
        }
        if !self.conns.iter().any(|i| phones(&i)) && self.devices.found.is_empty() {
            devs = devs.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(t.subtle)
                    .child("Plug in a phone with a USB cable to see it here."),
            );
        }
        if self.devices.adb_waiting {
            devs =
                devs.child(div().px_3().py_1().text_xs().text_color(t.text).child(
                    "A phone is asking whether to allow this computer: allow it on the phone.",
                ));
        }
        if let Some((words, bad)) = &self.note {
            devs = devs.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(if *bad { t.danger } else { t.text })
                    .child(words.clone()),
            );
        }
        let mut srv = div().flex().flex_col();
        for c in &self.servers {
            let id = c.id.clone();
            let (edit_id, remove_id) = (id.clone(), id.clone());
            let buttons = div()
                .flex()
                .flex_row()
                .flex_none()
                .child(icon_button(
                    SharedString::from(format!("edit-{id}")),
                    Icon::Edit,
                    "Change",
                    true,
                    t,
                    cx.listener(move |this, _, window, cx| {
                        this.open_form(Some(edit_id.clone()), window, cx)
                    }),
                ))
                .child(icon_button(
                    SharedString::from(format!("remove-{id}")),
                    Icon::Close,
                    "Remove from the connections",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| this.remove_server(remove_id.clone(), cx)),
                ));
            let name = format!("{} ({})", c.name(), c.kind.label());
            if let Some(info) = self.server_info(c) {
                srv = srv.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(item(
                            format!("srv-{id}").into(),
                            Icon::Server,
                            name,
                            info.id.clone(),
                            info.default_dir.clone(),
                            0,
                            cx,
                        )))
                        .child(buttons),
                );
                for (j, (qname, path)) in info.quick_dirs.iter().enumerate() {
                    srv = srv.child(item(
                        format!("srv-{id}-{j}").into(),
                        Icon::Folder,
                        qname.clone(),
                        info.id.clone(),
                        path.clone(),
                        1,
                        cx,
                    ));
                }
                continue;
            }
            if let Some(m) = self.mount_of(c) {
                let path = m.path.clone();
                srv = srv.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(item(
                            format!("srv-{id}").into(),
                            Icon::Server,
                            name,
                            "mac".into(),
                            m.path.clone(),
                            0,
                            cx,
                        )))
                        .child(icon_button(
                            SharedString::from(format!("unmount-{id}")),
                            Icon::Eject,
                            "Disconnect (unmount)",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.unmount(path.clone(), cx)),
                        ))
                        .child(buttons),
                );
                continue;
            }
            let (status, bad) = match self.server_state.get(&id) {
                Some(Server::Connecting) => ("Connecting…".to_string(), false),
                Some(Server::Failed(e)) => (e.clone(), true),
                None => ("Not connected. Click it to connect.".to_string(), false),
            };
            let conn = c.clone();
            srv = srv.child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(
                                div()
                                    .id(SharedString::from(format!("srv-{id}")))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .mx_1()
                                    .px_2()
                                    .h(px(26.))
                                    .rounded_md()
                                    .text_color(t.muted)
                                    .hover(|s| s.bg(t.hover))
                                    .child(icon(Icon::Server, t.line))
                                    .child(div().flex_1().truncate().child(name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.connect_server(conn.clone(), true, cx)
                                    })),
                            )
                            .child(buttons),
                    )
                    .child(
                        div()
                            .pl(px(36.))
                            .pr_2()
                            .pb_1()
                            .text_xs()
                            .text_color(if bad { t.danger } else { t.muted })
                            .child(status),
                    ),
            );
        }
        if self.servers.is_empty() {
            srv = srv.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(t.subtle)
                    .child("No servers yet: add one with +."),
            );
        }
        let mut buttons: HashMap<&str, gpui::AnyElement> = HashMap::from([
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
                    cx.listener(|this, _, window, cx| this.open_form(None, window, cx)),
                )
                .into_any_element(),
            ),
        ]);
        let mut bodies = HashMap::from([
            ("favs", favs),
            ("workspaces", ws),
            ("pairs", pairs),
            ("mac", mac),
            ("devices", devs),
            ("servers", srv),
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
                cx.listener(move |this, _, _, cx| {
                    let mut p = prefs(cx);
                    if !p.side_hidden.remove(key) {
                        p.side_hidden.insert(key.to_string());
                    }
                    cx.set_global(p);
                    this.side_menu = None;
                    this.remember(cx);
                    cx.notify();
                }),
            ));
        }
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
