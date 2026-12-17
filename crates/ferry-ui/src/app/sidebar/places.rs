//! The sidebar's favourites and the computer's places, and a folder's menu there.

use super::*;

/// `favs` with `folders` put at place `at` (0 before the first; `None`, after the last), in
/// their order: one there already is moved there. False when nothing changed.
fn favs_with(favs: &mut Vec<String>, folders: &[String], at: Option<usize>) -> bool {
    let before = favs.clone();
    let mut at = at.unwrap_or(favs.len()).min(favs.len());
    for f in folders {
        if let Some(j) = favs.iter().position(|x| x == f) {
            favs.remove(j);
            if j < at {
                at -= 1;
            }
        }
        favs.insert(at, f.clone());
        at += 1;
    }
    *favs != before
}

/// Whether items dropped on sidebar row `row` are added to Favourites rather than taken into its
/// folder: folders of the computer's, all of them, on a row of Favourites or a folder opened
/// under one.
pub(in crate::app) fn fav_row_adds(row: &str, d: &crate::pane::Dragged) -> bool {
    row.starts_with("fav-") && d.all_folders()
}

/// A row of Favourites, or a folder opened under one: while folders of the computer's are dragged
/// it shows Favourites' highlight rather than its own, as they're added to it (`fav_row_adds`),
/// not taken into its folder.
fn adds_folders(row: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    row.drag_over::<crate::pane::Dragged>(|s, _, _, cx| {
        if crate::pane::folder_dragging(cx) {
            s.bg(gpui::transparent_black())
        } else {
            s
        }
    })
}

impl Ferry {
    /// The first time, puts the computer's usual folders but the home folder (which is under
    /// the computer's heading) at the top of Favourites, as favourites like any other.
    pub(in crate::app) fn add_usual_favs(&mut self, cx: &mut Context<Self>) {
        let mut p = prefs(cx);
        if p.usual_favs {
            return;
        }
        let home = crate::places::home();
        let usual: Vec<String> = self
            .places
            .iter()
            .map(|pl| pl.path.clone())
            .filter(|path| *path != home && !self.favs.contains(path))
            .collect();
        self.favs.splice(0..0, usual);
        p.usual_favs = true;
        cx.set_global(p);
        self.remember(cx);
    }

    /// Favourites: folders kept, each opening out into its folders. Folders of the computer's
    /// dropped anywhere in it are added where the bar shows; other items dropped on a row go
    /// into its folder.
    pub(in crate::app) fn favs_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let mut favs = div().flex().flex_col();
        let list = crate::app::SideList::Favs;
        for (i, path) in self.favs.iter().enumerate() {
            let gone = path.clone();
            let name = match ferry_core::device::basename(path) {
                "" => path.clone(),
                n => n.to_string(),
            };
            // The computer's usual folders, as they're named under its heading.
            let usual = self.places.iter().find(|p| p.path == *path);
            let shown_name: SharedString = usual.map_or(name.clone(), |p| p.name.clone()).into();
            let row = adds_folders(self.side_item(
                format!("fav-{i}").into(),
                if usual.is_some() {
                    Icon::Folder
                } else {
                    Icon::Star
                },
                usual.map_or(name, |p| p.name.clone()),
                "pc".into(),
                path.clone(),
                0,
                true,
                cx,
            ));
            let row = super::row_buttons(
                row,
                format!("fav-{i}"),
                icon_button(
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
                ),
                t,
            );
            let kids = self.side_kids(&format!("fav-{i}"), "pc", path, 0, cx);
            favs = favs.child(self.reorderable(row, list, i, shown_name, !kids.is_empty(), cx));
            favs = favs.children(
                kids.into_iter()
                    .map(|k| Self::under_row(adds_folders(k), list, i, cx)),
            );
        }
        let favs = self
            .drop_list(favs, list, self.favs.len(), cx)
            .on_drop(cx.listener(|this, d: &crate::pane::Dragged, _, cx| this.add_favs(d, cx)));
        // A line of room under the list always, and while a folder is dragged a box saying
        // it's added.
        let dragging = crate::pane::folder_dragging(cx);
        div().flex().flex_col().child(favs).child(
            div()
                .id("fav-add")
                .mx(px(SIDE_MX))
                .when(!dragging, |d| d.h(px(6.)))
                .when(dragging, |d| {
                    d.my_1()
                        .pl(side_pl(1) - px(SIDE_MX))
                        .pr_2()
                        .h(px(crate::theme::size::row()))
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(crate::theme::size::r8())
                        .border_1()
                        .border_dashed()
                        .border_color(t.line_strong)
                        .text_xs()
                        .text_color(t.subtle)
                        .child(icon(Icon::Star, t.subtle))
                        .child("Drop a folder in Favourites to add it")
                }),
        )
    }

    /// Adds the folders among `d`, dragged from a list on the computer, to the Favourites. A
    /// row of Favourites calls this itself (`fav_row_adds`): a row refusing the drop with
    /// `can_drop` wouldn't let it through to the section, as GPUI ends a drag it refuses.
    pub(in crate::app) fn add_favs(&mut self, d: &crate::pane::Dragged, cx: &mut Context<Self>) {
        let at = self.dropped_at(crate::app::SideList::Favs);
        if d.src != "pc" {
            return;
        }
        let folders: Vec<String> = d
            .paths
            .iter()
            .filter(|p| ferry_core::platform::native(p).is_dir())
            .cloned()
            .collect();
        if favs_with(&mut self.favs, &folders, at) {
            self.remember(cx);
        }
        cx.notify();
    }

    /// The computer's home folder (its other usual folders are put in Favourites) and disks.
    pub(in crate::app) fn mac_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let list = crate::app::SideList::Computer;
        let home = crate::places::home();
        // Each row with the folders opened under it, as `natural_keys` has them.
        let mut rows: Vec<Option<(gpui::Stateful<gpui::Div>, SharedString, Vec<_>)>> = vec![];
        for (i, p) in self
            .places
            .iter()
            .enumerate()
            .filter(|(_, p)| p.path == home)
        {
            let row = self.side_item(
                format!("place-{i}").into(),
                Icon::Folder,
                p.name.clone(),
                "pc".into(),
                p.path.clone(),
                0,
                true,
                cx,
            );
            let kids = self.side_kids(&format!("place-{i}"), "pc", &p.path, 0, cx);
            rows.push(Some((row, p.name.clone().into(), kids)));
        }
        for (i, (name, path)) in self.devices.drives.iter().enumerate() {
            let ejectable = self.devices.ejectable.contains(path);
            let gone = path.clone();
            let row = self.side_item(
                format!("drive-{i}").into(),
                Icon::Drive,
                name.clone(),
                "pc".into(),
                path.clone(),
                0,
                true,
                cx,
            );
            // Eject shows while the pointer is over the drive, as Favourites' buttons do.
            let row = if ejectable {
                super::row_buttons(
                    row,
                    format!("drive-row-{i}"),
                    icon_button(
                        SharedString::from(format!("eject-{i}")),
                        Icon::Eject,
                        format!("Eject {name}"),
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.eject(gone.clone(), cx)),
                    ),
                    t,
                )
            } else {
                row
            };
            let kids = self.side_kids(&format!("drive-{i}"), "pc", path, 0, cx);
            rows.push(Some((row, name.clone().into(), kids)));
        }
        let mut mac = div().flex().flex_col();
        let order = self.row_order(list, cx);
        let len = order.len();
        for (at, n) in order.into_iter().enumerate() {
            let Some((row, name, kids)) = rows.get_mut(n).and_then(Option::take) else {
                continue;
            };
            mac = mac.child(self.reorderable(row, list, at, name, !kids.is_empty(), cx));
            mac = mac.children(kids.into_iter().map(|k| Self::under_row(k, list, at, cx)));
        }
        div().child(self.drop_list(mac, list, len, cx))
    }

    /// A field in place of a sidebar folder's name, to type a new one: the row stays where it
    /// is, and no folder is opened for it. Return renames it; Escape leaves it.
    pub(in crate::app) fn start_side_rename(
        &mut self,
        row: SharedString,
        src: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::text_field::{FieldEvent, TextField};
        let name = basename(&path).to_string();
        let f = cx.new(|cx| TextField::new(&name, 0..name.len(), cx));
        let sub = cx.subscribe_in(&f, window, move |this, _, ev: &FieldEvent, window, cx| {
            match ev {
                FieldEvent::Submit(text) => {
                    let name = text.trim().to_string();
                    this.side_rename_to(src.clone(), path.clone(), name, cx);
                }
                FieldEvent::Cancel => {}
                FieldEvent::Changed(_) => return,
            }
            this.side_rename = None;
            this.active_pane().read(cx).focus(window);
            cx.notify();
        });
        window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx));
        self.side_rename = Some((row, f, sub));
        cx.notify();
    }

    /// Renames the sidebar folder `path` on `src` to `name`, in the background; what showed it
    /// or was in it follows (a pane inside it goes to its new path).
    fn side_rename_to(&mut self, src: String, path: String, name: String, cx: &mut Context<Self>) {
        let old = basename(&path).to_string();
        if name.is_empty() || name == old {
            return;
        }
        let fail = |this: &mut Self, why: String, cx: &mut Context<Self>| {
            this.active_pane().update(cx, |p, cx| p.tell(why, true, cx));
        };
        if name.contains(['/', '\\']) {
            return fail(self, format!("A name can't have / or \\ in it: {name}"), cx);
        }
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => return fail(self, e.to_string(), cx),
        };
        cx.spawn(async move |this, cx| {
            let (p, n) = (path.clone(), name.clone());
            let done = cx
                .background_executor()
                .spawn(async move { dev.rename(&p, &n).map_err(|e| e.to_string()) })
                .await;
            let _ = this.update(cx, |this, cx| match done {
                Ok(now) => {
                    let u = Undo::Renames {
                        src: src.clone(),
                        items: vec![(now.clone(), old.clone())],
                    };
                    this.favs_follow(&u, false, cx);
                    this.undos.push((format!("Renamed {old} to {name}"), u));
                    this.folder_moved(&src, &path, &now, cx);
                }
                Err(why) => fail(this, why, cx),
            });
        })
        .detach();
    }

    /// After the folder `old` on `src` became `new`: its folder is listed again, in the sidebar
    /// and the panes showing it; panes inside it go to the same place in `new`.
    fn folder_moved(&mut self, src: &str, old: &str, new: &str, cx: &mut Context<Self>) {
        let dir = dirname(old);
        self.side_open
            .retain(|(s, p), _| !(s == src && (p == old || inside(old, p))));
        if self.side_open.contains_key(&(src.to_string(), dir.clone())) {
            self.side_list(src.to_string(), dir.clone(), cx);
        }
        for pane in self.every() {
            let shown = self.panes.contains(&pane);
            pane.update(cx, |p, cx| {
                if p.src != src {
                    return;
                }
                p.doc_moved(old, new, cx);
                if p.path == dir {
                    p.reload(shown, cx);
                } else if p.path == old || inside(old, &p.path) {
                    let to = format!("{new}{}", &p.path[old.len()..]);
                    p.go(src, to, cx);
                }
            });
        }
        cx.notify();
    }

    /// A sidebar folder's menu: ways to open it and where else to see it, what goes in
    /// it, its path, Favourites and properties, Eject for a disk that can be taken out, and
    /// renaming and deleting it.
    pub(in crate::app) fn place_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, row, src, path) = self.place_menu.clone()?;
        let t = theme(cx);
        let mac = src == "pc";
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
            Icon::NewTab,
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
        m = m.child(crate::widgets::separator(t));
        // What goes in it: done by the active pane, gone there first. Nothing goes on an
        // Everything or fsd server, nor at the top of an MTP phone (its storages).
        let writable = self.conns.iter().find(|c| c.id == src).is_none_or(|c| {
            !matches!(c.transport, "everything" | "fsd") && !(c.transport == "mtp" && path == "/")
        });
        let in_it: [(&str, Icon, &str, Box<dyn gpui::Action>); 3] = [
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
            (
                "place-paste",
                Icon::Paste,
                "Paste",
                Box::new(crate::pane::Paste),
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
            let fav = self.favs.contains(&path);
            let p = path.clone();
            m = m.child(crate::widgets::menu_item(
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
            let (s, p) = (src.clone(), path.clone());
            m = m.child(crate::widgets::menu_item(
                "place-rename",
                Icon::Rename,
                "Rename",
                "",
                !read_only,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    this.start_side_rename(row.clone(), s.clone(), p.clone(), window, cx);
                }),
            ));
            let (s, p) = (src.clone(), path.clone());
            m = m.child(crate::widgets::danger_menu_item(
                "place-delete",
                Icon::Trash,
                delete,
                "",
                !read_only,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    let pane = this.active_pane();
                    pane.update(cx, |pane, cx| {
                        pane.act_on(&s, p.clone(), crate::pane::FolderAct::Delete, cx)
                    });
                    pane.read(cx).focus(window);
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

#[cfg(test)]
mod tests {
    use super::{fav_row_adds, favs_with};
    use crate::pane::Dragged;

    /// Folders of the computer's dropped on a row of Favourites, or a folder opened under one,
    /// are added; a file among them, or a phone's folder, goes into the row's folder instead.
    #[test]
    fn folders_dropped_on_a_favourites_row_are_added() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, f) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("f"),
        );
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        std::fs::write(&f, "x").unwrap();
        let app = |p: &std::path::Path| ferry_core::platform::app_path(p);
        let drag = |src: &str, paths: Vec<String>| Dragged {
            src: src.into(),
            paths,
        };
        let folders = drag("pc", vec![app(&a), app(&b)]);
        assert!(fav_row_adds("fav-0", &folders));
        assert!(fav_row_adds("fav-2/Projects/rust", &folders));
        assert!(!fav_row_adds("place-0", &folders), "the home folder's row");
        assert!(!fav_row_adds("fav-0", &drag("pc", vec![app(&a), app(&f)])));
        assert!(!fav_row_adds("fav-0", &drag("phone", vec![app(&a)])));
        assert!(!fav_row_adds("fav-0", &drag("pc", vec![])));
    }

    /// Folders dropped in Favourites go where the bar is, in their order; one there already
    /// moves there rather than showing twice.
    #[test]
    fn folders_go_where_the_bar_is() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut favs = s(&["/a", "/b", "/c"]);
        assert!(favs_with(&mut favs, &s(&["/x", "/y"]), Some(1)));
        assert_eq!(favs, s(&["/a", "/x", "/y", "/b", "/c"]));
        assert!(favs_with(&mut favs, &s(&["/c"]), Some(0)));
        assert_eq!(favs, s(&["/c", "/a", "/x", "/y", "/b"]));
        assert!(favs_with(&mut favs, &s(&["/a", "/z"]), None));
        assert_eq!(favs, s(&["/c", "/x", "/y", "/b", "/a", "/z"]));
        assert!(!favs_with(&mut favs, &s(&["/z"]), None));
        assert!(!favs_with(&mut favs, &[], Some(2)));
    }
}
