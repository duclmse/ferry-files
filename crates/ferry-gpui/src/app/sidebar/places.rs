//! The sidebar's favourites and the computer's places, and a folder's menu there.

use super::*;

impl Ferry {
    /// Favourites: folders kept, each opening out into its folders.
    pub(in crate::app) fn favs_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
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
        favs
    }

    /// The computer's places and disks.
    pub(in crate::app) fn mac_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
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
        mac
    }

    /// A sidebar folder's menu: ways to open it, where else to see it, its path, Favourites,
    /// and Eject for a disk that can be taken out.
    pub(in crate::app) fn place_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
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
}
