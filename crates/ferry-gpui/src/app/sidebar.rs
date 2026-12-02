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
                    .child(div().flex_1().min_w_0().child(self.side_item(
                        format!("fav-{i}").into(),
                        Icon::Star,
                        name,
                        "mac".into(),
                        path.clone(),
                        0,
                        true,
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
            favs = favs.children(self.side_kids(&format!("fav-{i}"), "mac", path, 0, cx));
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
            mac = mac.child(self.side_item(
                format!("place-{i}").into(),
                Icon::Folder,
                p.name.clone(),
                "mac".into(),
                p.path.clone(),
                0,
                true,
                cx,
            ));
            mac = mac.children(self.side_kids(&format!("place-{i}"), "mac", &p.path, 0, cx));
        }
        for (i, (name, path)) in self.devices.drives.iter().enumerate() {
            let ejectable = self.devices.ejectable.contains(path);
            let gone = path.clone();
            mac = mac.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(self.side_item(
                        format!("drive-{i}").into(),
                        Icon::Drive,
                        name.clone(),
                        "mac".into(),
                        path.clone(),
                        0,
                        true,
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
            mac = mac.children(self.side_kids(&format!("drive-{i}"), "mac", path, 0, cx));
        }
        let mut devs = div().flex().flex_col();
        let phones = |i: &&Info| matches!(i.transport, "adb" | "mtp" | "iphone");
        let follow = prefs(cx).follow_folder;
        let (here_src, here_path) = {
            let p = self.active_pane().read(cx);
            (p.src.clone(), p.path.clone())
        };
        for c in self.conns.iter().filter(phones) {
            let id = c.id.clone();
            // Its folders fold away under its name, remembered for the device; showing the
            // current folder, they show while the active pane is in one of them.
            let fold = format!("dev:{}:{}", c.transport, c.label);
            let in_one = here_src == c.id
                && c.quick_dirs
                    .iter()
                    .any(|(_, p)| *p == here_path || inside(p, &here_path));
            let folded = prefs(cx).side_folded.contains(&fold) && !(follow && in_one);
            let fold_button = (!c.quick_dirs.is_empty()).then(|| {
                icon_button(
                    SharedString::from(format!("fold-{}", c.id)),
                    if folded {
                        Icon::Forward
                    } else {
                        Icon::ChevDown
                    },
                    if folded {
                        "Show folders"
                    } else {
                        "Hide folders"
                    },
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        let mut p = prefs(cx);
                        if !p.side_folded.remove(&fold) {
                            p.side_folded.insert(fold.clone());
                        }
                        cx.set_global(p);
                        this.remember(cx);
                        cx.notify();
                    }),
                )
            });
            devs = devs.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(self.side_item(
                        format!("dev-{}", c.id).into(),
                        Icon::Phone,
                        format!("{} ({})", c.label, c.transport),
                        c.id.clone(),
                        c.default_dir.clone(),
                        0,
                        false,
                        cx,
                    )))
                    .children(fold_button)
                    .child(icon_button(
                        SharedString::from(format!("disconnect-{}", c.id)),
                        Icon::Eject,
                        format!("Disconnect {}", c.label),
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.disconnect(id.clone(), cx)),
                    )),
            );
            for (j, (name, path)) in c.quick_dirs.iter().enumerate().filter(|_| !folded) {
                let id = format!("dev-{}-{j}", c.id);
                devs = devs.child(self.side_item(
                    id.clone().into(),
                    Icon::Folder,
                    name.clone(),
                    c.id.clone(),
                    path.clone(),
                    1,
                    true,
                    cx,
                ));
                devs = devs.children(self.side_kids(&id, &c.id, path, 1, cx));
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
                        this.open_form(Some(edit_id.clone()), None, window, cx)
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
                // An index of all its drives: searched from the top, as the Tauri app does.
                let buttons = if matches!(info.transport, "everything" | "fsd") {
                    let src = info.id.clone();
                    div()
                        .flex()
                        .flex_row()
                        .flex_none()
                        .child(icon_button(
                            SharedString::from(format!("search-{id}")),
                            Icon::Search,
                            format!("Search all of {}", c.name()),
                            true,
                            t,
                            cx.listener(move |this, _, window, cx| {
                                this.go(src.clone(), "/".into(), window, cx);
                                this.active_pane()
                                    .update(cx, |p, cx| p.open_filter(window, cx));
                            }),
                        ))
                        .child(buttons)
                } else {
                    buttons
                };
                srv = srv.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(self.side_item(
                            format!("srv-{id}").into(),
                            Icon::Server,
                            name,
                            info.id.clone(),
                            info.default_dir.clone(),
                            0,
                            false,
                            cx,
                        )))
                        .child(buttons),
                );
                for (j, (qname, path)) in info.quick_dirs.iter().enumerate() {
                    let row = format!("srv-{id}-{j}");
                    srv = srv.child(self.side_item(
                        row.clone().into(),
                        Icon::Folder,
                        qname.clone(),
                        info.id.clone(),
                        path.clone(),
                        1,
                        true,
                        cx,
                    ));
                    srv = srv.children(self.side_kids(&row, &info.id, path, 1, cx));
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
                        .child(div().flex_1().min_w_0().child(self.side_item(
                            format!("srv-{id}").into(),
                            Icon::Server,
                            name,
                            "mac".into(),
                            m.path.clone(),
                            0,
                            false,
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
                    cx.listener(|this, _, window, cx| this.open_form(None, None, window, cx)),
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
            .children(self.place_menu(cx))
    }

    /// A sidebar folder's menu: ways to open it, where else to see it, its path, Favourites,
    /// and Eject for a disk that can be taken out.
    fn place_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, src, path) = self.place_menu.clone()?;
        let t = theme(cx);
        let mac = src == "mac";
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.place_menu = None;
            cx.notify();
        };
        let mut m = crate::widgets::menu_box(t);
        let (s, p) = (src.clone(), path.clone());
        m = m.child(crate::widgets::menu_item(
            "place-open",
            Icon::Folder,
            "Open",
            "",
            true,
            t,
            cx.listener(move |this, _, window, cx| {
                close(this, cx);
                this.go(s.clone(), p.clone(), window, cx);
            }),
        ));
        let (s, p) = (src.clone(), path.clone());
        m = m.child(crate::widgets::menu_item(
            "place-tab",
            Icon::Plus,
            "Open in new tab",
            "",
            true,
            t,
            cx.listener(move |this, _, window, cx| {
                close(this, cx);
                this.open_tab(Some((s.clone(), p.clone())), window, cx);
            }),
        ));
        if self.panes.len() > 1 {
            let (s, p) = (src.clone(), path.clone());
            m = m.child(crate::widgets::menu_item(
                "place-other",
                Icon::Split,
                "Open in the other pane",
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    let other = (this.active + 1) % this.panes.len();
                    this.activate(other, window, cx);
                    this.go(s.clone(), p.clone(), window, cx);
                }),
            ));
        }
        m = m.child(crate::widgets::separator(t));
        // What goes in it: done by the active pane, gone there first. Nothing goes on an
        // Everything or fsd server, nor at the top of an MTP phone (its storages).
        let writable = self.conns.iter().find(|c| c.id == src).is_none_or(|c| {
            !matches!(c.transport, "everything" | "fsd") && !(c.transport == "mtp" && path == "/")
        });
        let in_it: [(&str, Icon, &str, Box<dyn gpui::Action>); 3] = [
            (
                "place-paste",
                Icon::Copy,
                "Paste",
                Box::new(crate::pane::Paste),
            ),
            (
                "place-new-folder",
                Icon::FolderPlus,
                "New folder…",
                Box::new(crate::pane::NewFolder),
            ),
            (
                "place-new-file",
                Icon::FileText,
                "New text file…",
                Box::new(crate::pane::NewTextFile),
            ),
        ];
        for (id, i, label, action) in in_it {
            let (s, p) = (src.clone(), path.clone());
            m = m.child(crate::widgets::menu_item(
                id,
                i,
                label,
                "",
                writable,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    this.go(s.clone(), p.clone(), window, cx);
                    window.dispatch_action(action.boxed_clone(), cx);
                }),
            ));
        }
        m = m.child(crate::widgets::separator(t));
        if mac {
            let p = path.clone();
            m = m.child(crate::widgets::menu_item(
                "place-reveal",
                Icon::OpenOut,
                format!("Show in {}", ferry_core::platform::FILE_MANAGER),
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    cx.reveal_path(&ferry_core::platform::native(&p));
                }),
            ));
        }
        // A shell: on this computer, an adb phone or an SFTP server.
        let shell = mac
            || self
                .conns
                .iter()
                .find(|c| c.id == src)
                .is_some_and(|c| matches!(c.transport, "adb" | "sftp"));
        if shell {
            let (s, p) = (src.clone(), path.clone());
            m = m.child(crate::widgets::menu_item(
                "place-terminal",
                Icon::Terminal,
                "Open in terminal",
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    let pane = this.active_pane();
                    pane.update(cx, |pane, cx| pane.terminal_at(&s, p.clone(), window, cx));
                }),
            ));
        }
        let p = path.clone();
        m = m.child(crate::widgets::menu_item(
            "place-path",
            Icon::Path,
            "Copy path",
            "",
            true,
            t,
            cx.listener(move |this, _, _, cx| {
                close(this, cx);
                let shown = if mac {
                    ferry_core::platform::native(&p).display().to_string()
                } else {
                    p.clone()
                };
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(shown));
            }),
        ));
        if mac {
            let p = path.clone();
            m = m.child(crate::widgets::menu_item(
                "place-info",
                Icon::Info,
                crate::pane::PROPERTIES,
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    let pane = this.active_pane();
                    pane.update(cx, |pane, cx| pane.show_info(p.clone(), cx));
                }),
            ));
        }
        // The folder itself, unless it stays put: a device's top, a disk, or a folder the
        // device names (Home, Storage).
        let fixed = path == "/"
            || ferry_core::device::dirname(&path) == "/"
            || self.devices.drives.iter().any(|(_, p)| *p == path)
            || (mac && self.places.iter().any(|pl| pl.path == path))
            || self.conns.iter().find(|c| c.id == src).is_some_and(|c| {
                c.default_dir == path || c.quick_dirs.iter().any(|(_, d)| *d == path)
            });
        if !fixed {
            let read_only = self
                .conns
                .iter()
                .find(|c| c.id == src)
                .is_some_and(|c| matches!(c.transport, "everything" | "fsd"));
            m = m.child(crate::widgets::separator(t));
            let delete = if mac {
                format!("Move to {}…", crate::pane::trash_name())
            } else {
                "Delete folder if empty…".to_string()
            };
            let acts = [
                (
                    "place-rename",
                    Icon::Rename,
                    "Rename".to_string(),
                    crate::pane::FolderAct::Rename,
                ),
                (
                    "place-delete",
                    Icon::Trash,
                    delete,
                    crate::pane::FolderAct::Delete,
                ),
            ];
            for (id, i, label, act) in acts {
                let (s, p) = (src.clone(), path.clone());
                m = m.child(crate::widgets::menu_item(
                    id,
                    i,
                    label,
                    "",
                    !read_only,
                    t,
                    cx.listener(move |this, _, window, cx| {
                        close(this, cx);
                        let pane = this.active_pane();
                        pane.update(cx, |pane, cx| pane.act_on(&s, p.clone(), act, cx));
                        pane.read(cx).focus(window);
                    }),
                ));
            }
        }
        if mac {
            let fav = self.favs.contains(&path);
            let p = path.clone();
            m = m
                .child(crate::widgets::separator(t))
                .child(crate::widgets::menu_item(
                    "place-fav",
                    Icon::Star,
                    if fav {
                        "Remove from Favourites"
                    } else {
                        "Add to Favourites"
                    },
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        if this.favs.contains(&p) {
                            this.favs.retain(|f| *f != p);
                        } else {
                            this.favs.push(p.clone());
                        }
                        this.remember(cx);
                    }),
                ));
        }
        if mac && self.devices.ejectable.contains(&path) {
            let p = path.clone();
            m = m
                .child(crate::widgets::separator(t))
                .child(crate::widgets::menu_item(
                    "place-eject",
                    Icon::Eject,
                    format!("Eject {}", ferry_core::device::basename(&path)),
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        this.eject(p.clone(), cx);
                    }),
                ));
        }
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("place-menu").occlude().on_mouse_down_out(cx.listener(
                        |this, _, _, cx| {
                            this.place_menu = None;
                            cx.notify();
                        },
                    )),
                ),
            )
            .with_priority(1),
        )
    }

    /// A row of the sidebar that opens its folder in the active pane (a phone or server's at
    /// `depth` 0: where that side was last in it). In a `tree`, an arrow before it shows the
    /// folders in it.
    #[allow(clippy::too_many_arguments)]
    fn side_item(
        &self,
        id: SharedString,
        i: Icon,
        name: String,
        src: String,
        path: String,
        depth: usize,
        tree: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = theme(cx);
        let here = {
            let p = self.active_pane().read(cx);
            p.src == src && p.path == path
        };
        let twisty = tree.then(|| {
            let state = self.side_open.get(&(src.clone(), path.clone()));
            let open = state.is_some();
            // Nothing to show under it once listed and empty.
            let leaf = matches!(state, Some(Some(k)) if k.is_empty());
            let tip = if open { "Hide folders" } else { "Show folders" };
            let (s, p) = (src.clone(), path.clone());
            div()
                .id(SharedString::from(format!("{id}-fold")))
                .size(px(16.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(crate::theme::size::r4())
                .when(!leaf, |d| {
                    d.child(crate::widgets::sized_icon(
                        if open { Icon::ChevDown } else { Icon::Forward },
                        12.,
                        t.subtle,
                    ))
                    .hover(|s| s.bg(t.hover_strong))
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.side_toggle(s.clone(), p.clone(), cx);
                    }))
                })
        });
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
            .when(tree, |d| d.ml(px(-6.)).gap_1())
            .children(twisty)
            .child(icon(i, if here { t.accent } else { t.muted }))
            .child(div().flex_1().truncate().child(name))
            .on_mouse_down(gpui::MouseButton::Right, {
                let (src, path) = (src.clone(), path.clone());
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.side_menu = None;
                    this.place_menu = Some((ev.position, src.clone(), path.clone()));
                    cx.notify();
                })
            })
            // Items dragged from a list drop into it.
            .drag_over::<crate::pane::Dragged>(move |s, _, _, cx| s.bg(theme(cx).selected))
            .on_drop({
                let (src, path) = (src.clone(), path.clone());
                cx.listener(move |this, d: &crate::pane::Dragged, window, cx| {
                    this.side_drop(d, src.clone(), path.clone(), window, cx)
                })
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                // A phone or server: where this side was last in it.
                if depth == 0 && src != "mac" {
                    this.go_device(&src, path.clone(), cx);
                    this.active_pane().read(cx).focus(window);
                } else {
                    this.go(src.clone(), path.clone(), window, cx)
                }
            }))
    }

    /// Items dropped on a sidebar folder: moved on the same device, else copied, with the
    /// list's keys for copying or moving instead.
    fn side_drop(
        &mut self,
        d: &crate::pane::Dragged,
        src: String,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Not into one of the dragged folders, nor into the folder they're already in.
        if d.src == src
            && d.paths
                .iter()
                .any(|p| dir == *p || dir.starts_with(&format!("{p}/")) || dirname(p) == dir)
        {
            return;
        }
        let m = window.modifiers();
        let (copy, mv) = if cfg!(target_os = "macos") {
            (m.alt, m.platform)
        } else {
            (m.control, m.shift)
        };
        let moving = !copy && (mv || d.src == src);
        let to = self.active_pane();
        self.transfer_with(
            d.src.clone(),
            d.paths.clone(),
            to,
            Some((src, dir)),
            moving,
            false,
            cx,
        );
    }

    /// The rows under an open sidebar folder, and under those open in it, and so on down.
    fn side_kids(
        &self,
        id: &str,
        src: &str,
        path: &str,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let mut out = vec![];
        let Some(Some(kids)) = self.side_open.get(&(src.to_string(), path.to_string())) else {
            return out;
        };
        for (name, p) in kids.clone() {
            let row = format!("{id}/{name}");
            out.push(
                self.side_item(
                    row.clone().into(),
                    Icon::Folder,
                    name,
                    src.into(),
                    p.clone(),
                    depth + 1,
                    true,
                    cx,
                )
                .into_any_element(),
            );
            out.extend(self.side_kids(&row, src, &p, depth + 1, cx));
        }
        out
    }

    /// Opens a sidebar folder, listing the folders in it, or closes it.
    fn side_toggle(&mut self, src: String, path: String, cx: &mut Context<Self>) {
        if self
            .side_open
            .remove(&(src.clone(), path.clone()))
            .is_none()
        {
            self.side_list(src, path, cx);
        }
        cx.notify();
    }

    /// Lists the folders in a sidebar folder in the background, by name; one that can't be
    /// listed shows nothing under it.
    pub(super) fn side_list(&mut self, src: String, path: String, cx: &mut Context<Self>) {
        let Ok(dev) = self.st.source(Some(&src)) else {
            return;
        };
        self.side_open.insert((src.clone(), path.clone()), None);
        let hidden = prefs(cx).hidden;
        cx.spawn(async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_executor()
                    .spawn(async move { crate::folder::read_with(&dev, &path, hidden) })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                let key = (src, path);
                // Closed meanwhile.
                if !matches!(this.side_open.get(&key), Some(None)) {
                    return;
                }
                let mut dirs: Vec<(String, String)> = read
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|e| e.dir)
                    .map(|e| (e.name, e.path))
                    .collect();
                dirs.sort_by_key(|(n, _)| n.to_lowercase());
                this.side_open.insert(key, Some(dirs));
                this.side_follow(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Showing the current folder: opens the sidebar's folders the active pane is inside (never
    /// closing any for that), down to it as each is listed.
    pub(super) fn side_follow(&mut self, cx: &mut Context<Self>) {
        if !prefs(cx).follow_folder {
            return;
        }
        let (src, cwd) = {
            let p = self.active_pane().read(cx);
            (p.src.clone(), p.path.clone())
        };
        let mut shown: Vec<String> = self
            .side_open
            .iter()
            .filter(|((s, _), _)| *s == src)
            .flat_map(|(_, k)| k.iter().flatten().map(|(_, p)| p.clone()))
            .collect();
        if src == "mac" {
            shown.extend(self.favs.iter().cloned());
            shown.extend(self.places.iter().map(|p| p.path.clone()));
            shown.extend(self.devices.drives.iter().map(|d| d.1.clone()));
        } else {
            for i in self.conns.iter().filter(|c| c.id == src) {
                shown.extend(i.quick_dirs.iter().map(|d| d.1.clone()));
            }
        }
        for p in shown {
            if inside(&p, &cwd) && !self.side_open.contains_key(&(src.clone(), p.clone())) {
                self.side_list(src.clone(), p, cx);
            }
        }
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
