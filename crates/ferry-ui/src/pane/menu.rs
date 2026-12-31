//! The context menu.

use super::*;
use crate::scrollbar::WheelOnAxis;
use crate::widgets::Named as _;

impl Pane {
    /// Upload: files picked on the computer are copied into this folder on the device.
    pub(super) fn upload(&mut self, _: &Upload, _: &mut Window, cx: &mut Context<Self>) {
        if self.src == "pc" || self.is_from_anywhere() {
            return;
        }
        let picked = crate::browse::paths(
            cx,
            gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("Upload".into()),
            },
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(files))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let (dev, dir) = (this.dev.clone(), this.path.clone());
                let n = files.len();
                this.work(
                    format!("Uploading {n} {}", if n == 1 { "file" } else { "files" }),
                    move || {
                        Ok(Some(
                            ferry_core::files::upload(&dev, &dir, &files).join("\n"),
                        ))
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// Download: the file picked is copied to where it's saved on the computer.
    pub(super) fn download(&mut self, _: &Download, _: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.chosen().into_iter().next().filter(|e| !e.dir) else {
            return;
        };
        if self.src == "pc" || self.selected.len() != 1 {
            return;
        }
        let home = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let to = crate::browse::new_path(cx, &home, Some(&e.name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = to.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let dev = this.dev.clone();
                this.work(
                    format!("Downloading {}", e.name),
                    move || {
                        ferry_core::files::download(&dev, &e.path, &dest)?;
                        Ok(Some(format!("Saved to {}", platform::shown_native(&dest))))
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    pub(super) fn right_click(
        &mut self,
        i: Option<usize>,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        cx.emit(PaneEvent::Activated);
        if let Some(i) = i {
            if !self.selected.contains(&i) || self.joined_pick().is_some() {
                self.select_only(i, cx);
            }
        } else {
            self.pick_none();
            self.show_preview(cx);
        }
        self.open_menu(ev.position, i.is_some(), cx);
    }

    /// Right-clicked on the `k`th of the folders joined with item `i` on its row of the tree: that
    /// folder is what's picked, and its menu opens.
    pub(super) fn right_click_joined(
        &mut self,
        i: usize,
        k: usize,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(e) = self.places.get(i).and_then(|p| p.over.get(k)).cloned() else {
            return;
        };
        cx.emit(PaneEvent::Activated);
        self.selected = BTreeSet::from([i]);
        (self.cursor, self.anchor) = (Some(i), Some(i));
        self.joined = Some(e);
        self.show_preview(cx);
        self.open_menu(ev.position, true, cx);
    }

    /// Right-clicked on the item `path` of the column of the folder `dir`, not the one shown:
    /// that folder is shown with the item picked, then its menu opens (the menu acts on what's
    /// picked in the folder shown).
    pub(super) fn column_menu(
        &mut self,
        dir: String,
        path: String,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        cx.emit(PaneEvent::Activated);
        self.pending_act = Some(FolderAct::Menu(at));
        let src = self.src.clone();
        self.pending_select = Some(path);
        self.go(&src, dir, cx);
    }

    /// Right-clicked on the empty space of the column of the folder `dir`: that folder is
    /// shown with nothing picked, then its own menu opens, as on the shown folder's space.
    pub(super) fn column_folder_menu(
        &mut self,
        dir: String,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        cx.emit(PaneEvent::Activated);
        if dir == self.path {
            self.pick_none();
            self.show_preview(cx);
            self.open_menu(at, false, cx);
            return;
        }
        self.pending_act = Some(FolderAct::FolderMenu(at));
        self.pending_select = None;
        let src = self.src.clone();
        self.go(&src, dir, cx);
    }

    /// Opens the menu at `at`: an item's (on what's picked) or the folder's.
    pub(crate) fn open_menu(&mut self, at: Point<Pixels>, on_item: bool, cx: &mut Context<Self>) {
        let (label, can) = paste_label(cx);
        self.paste_label = label.into();
        self.can_paste = can;
        self.menu = Some((at, on_item));
        self.sub = None;
        if on_item {
            self.check_pdf(cx);
        }
        #[cfg(feature = "fsd")]
        self.check_code(on_item, cx);
        // Found again for this menu's Run script, in case the scripts folder changed.
        crate::scripts::find_again(cx);
        cx.notify();
    }

    /// The folder of the computer's the menu is for: the one picked alone, or the one shown.
    #[cfg(feature = "fsd")]
    fn menu_dir(&self, on_item: bool) -> Option<String> {
        if self.src != "pc" || ferry_core::inside::is_inside(&self.path) {
            return None;
        }
        match on_item {
            true => match self.chosen().as_slice() {
                [e] if e.dir => Some(e.path.clone()),
                _ => None,
            },
            false => (!self.is_search()).then(|| self.path.clone()),
        }
    }

    /// Asks off the UI thread how that folder stands with fsd's code index.
    #[cfg(feature = "fsd")]
    fn check_code(&mut self, on_item: bool, cx: &mut Context<Self>) {
        self.menu_code = None;
        let Some(dir) = self.menu_dir(on_item) else {
            return;
        };
        let api = crate::code_index::api(cx);
        cx.spawn(async move |this, cx| {
            let d = dir.clone();
            let of = cx.background_executor().spawn(async move { api.of(&d) });
            let of = of.await;
            let _ = this.update(cx, |this, cx| {
                // Another folder's menu may be open by now.
                let open = this.menu.map(|(_, on_item)| this.menu_dir(on_item));
                if open.flatten().as_ref() == Some(&dir) {
                    this.menu_code = of.map(|of| (dir, of));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The menu's item for the code index of `dir`, the menu's folder. None with no fsd that
    /// has one, and in a code folder that's further up.
    #[cfg(feature = "fsd")]
    fn code_item(&self, dir: &str, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (_, of) = self.menu_code.as_ref().filter(|(d, _)| d == dir)?;
        let (words, action): (_, Box<dyn gpui::Action>) = match &of.folder {
            None => (
                "Index code in this folder",
                Box::new(crate::app::IndexCode(dir.to_string())),
            ),
            Some(f) if of.own => (
                "Stop indexing code…",
                Box::new(crate::app::StopIndexingCode(f.path.clone())),
            ),
            Some(_) => return None,
        };
        let t = theme(cx);
        let row = act_item("m-code", Icon::Database, words, "", true, action, t, cx);
        Some(row.into_any_element())
    }

    /// Finds out off the UI thread whether the one PDF picked is locked, for Remove password….
    fn check_pdf(&mut self, cx: &mut Context<Self>) {
        let pdfs = self.chosen_pdfs();
        let [e] = pdfs.as_slice() else {
            return;
        };
        let of = (self.src.clone(), e.clone());
        if self.pdf_locked.as_ref().is_some_and(|(was, _)| *was == of) {
            return;
        }
        let (dev, e) = (self.dev.clone(), e.clone());
        cx.spawn(async move |this, cx| {
            let locked =
                cx.background_executor()
                    .spawn(async move {
                        ferry_core::preview::pdf::unlock::is_locked(&dev, &e.path, e.size)
                    })
                    .await;
            let _ = this.update(cx, |this, cx| {
                this.pdf_locked = Some((of, locked));
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether the one PDF picked is known to be locked.
    pub(super) fn pdf_is_locked(&self) -> bool {
        match (self.chosen_pdfs().as_slice(), &self.pdf_locked) {
            ([e], Some(((src, was), locked))) => *locked && *src == self.src && was == e,
            _ => false,
        }
    }

    /// The chevron of the item `which` opens from: with the pointer on it, `which` opens.
    fn sub_button(&self, which: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        crate::widgets::submenu_button(
            gpui::SharedString::from(format!("m-sub-{which}")),
            self.sub == Some(which),
            theme(cx),
            move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    if this.sub != Some(which) {
                        this.sub = Some(which);
                        cx.notify();
                    }
                });
            },
        )
    }

    /// The pointer on the item `which` opens from: another's submenu closes. Its own stays, as
    /// the way to one that opened on the left is over the item.
    fn keep_sub(&mut self, which: &'static str, on: bool, cx: &mut Context<Self>) {
        if on && self.sub.is_some_and(|s| s != which) {
            self.sub = None;
            cx.notify();
        }
    }

    /// A menu item that only opens `which` beside it: with the pointer on its chevron, or a click.
    pub(super) fn sub_trigger(
        &self,
        id: &'static str,
        which: &'static str,
        i: Icon,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = theme(cx);
        menu_item(id, i, label, "", true, t, |_, _, _| {})
            .relative()
            .child(self.sub_place(which))
            .child(self.sub_button(which, cx))
            .when(self.sub == Some(which), |d| d.bg(t.hover_strong))
            .on_hover(cx.listener(move |this, on: &bool, _, cx| this.keep_sub(which, *on, cx)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sub = Some(which);
                cx.notify();
            }))
    }

    /// Where the item that opens submenu `which` is, noted as it's drawn, for `beside` to open
    /// the submenu next to it; a child of that item, which must be `relative`. Without it the
    /// submenu never shows.
    fn sub_place(&self, which: &'static str) -> impl IntoElement {
        let room = self.sub_room.clone();
        gpui::canvas(
            move |b, window, _| {
                let w = window.viewport_size().width;
                room.borrow_mut().insert(which, (b, w));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// `trigger`, with its open submenu `sub` set aside (`sub_drawn`) to be drawn to its side
    /// (`placed_beside`). It goes beside the menu's `deferred`, not in it: GPUI panics on a
    /// `deferred` drawn inside another.
    pub(super) fn beside(
        &self,
        trigger: gpui::Stateful<gpui::Div>,
        sub: gpui::Stateful<gpui::Div>,
    ) -> gpui::AnyElement {
        let sub_at = self.sub_at.clone();
        let placed = self
            .sub
            .and_then(|w| self.sub_room.borrow().get(w).copied());
        // Not drawn yet: shown once its item's place is known, the next frame.
        if let Some(place) = placed {
            let menu = placed_beside(place, sub, move |b| sub_at.set(Some(b)), 2);
            self.sub_drawn.borrow_mut().push(menu);
        }
        trigger.into_any_element()
    }

    /// Sort by ▸: the keys and the direction, ticked as they are now.
    fn sort_menu(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let trigger = self.sub_trigger("m-sort", "sort", Icon::Sort, "Sort by", cx);
        if self.sub != Some("sort") {
            return trigger.into_any_element();
        }
        let t = theme(cx);
        let item = |id, i, label, keys, enabled, act, cx: &mut Context<Self>| {
            act_item(id, i, label, keys, enabled, act, t, cx).into_any_element()
        };
        let sub =
            menu_box(t)
                .id("sort-sub")
                .children(sort_items(self.sort, self.can_tag(), &item, cx));
        self.beside(trigger, sub)
    }

    /// Copy ▸: clicked, what's picked is copied (⌘C); beside it, its names or paths as text.
    fn copy_menu(&self, label: SharedString, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let trigger = act_item(
            "m-copy",
            Icon::Copy,
            label,
            keys("⌘C", "Ctrl+C"),
            true,
            Box::new(Copy),
            t,
            cx,
        )
        .relative()
        .child(self.sub_place("copy"))
        .child(self.sub_button("copy", cx))
        .when(self.sub == Some("copy"), |d| d.bg(t.hover_strong))
        .on_hover(cx.listener(|this, on: &bool, _, cx| this.keep_sub("copy", *on, cx)));
        if self.sub != Some("copy") {
            return trigger.into_any_element();
        }
        let sub = menu_box(t)
            .id("copy-sub")
            .child(act_item(
                "m-copy-name",
                Icon::FileText,
                "Copy name",
                "",
                true,
                Box::new(CopyName),
                t,
                cx,
            ))
            .child(act_item(
                "m-copy-path",
                Icon::Path,
                "Copy path",
                "",
                true,
                Box::new(CopyPath),
                t,
                cx,
            ));
        self.beside(trigger, sub)
    }

    /// Preview ▸, for one file: clicked, it's shown in the preview as usual; beside it, the
    /// other ways the preview can show it, and its insides as more columns in the column view.
    fn preview_as_menu(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        use crate::preview::As;
        let t = theme(cx);
        let trigger = menu_item(
            "m-preview",
            Icon::Preview,
            "Preview",
            "",
            true,
            t,
            cx.listener(|this, _, _, cx| {
                this.menu = None;
                this.preview_as(None, cx)
            }),
        )
        .relative()
        .child(self.sub_place("preview"))
        .child(self.sub_button("preview", cx))
        .when(self.sub == Some("preview"), |d| d.bg(t.hover_strong))
        .on_hover(cx.listener(|this, on: &bool, _, cx| this.keep_sub("preview", *on, cx)));
        if self.sub != Some("preview") {
            return trigger.into_any_element();
        }
        let name = self
            .chosen()
            .first()
            .map(|e| e.name.clone())
            .unwrap_or_default();
        let mut ways: Vec<(Option<As>, Icon, &'static str)> = vec![
            (Some(As::Bytes), Icon::Code, "As bytes"),
            (Some(As::Text), Icon::FileText, "As text"),
        ];
        if crate::preview::is_delimited(&name) {
            ways.push((Some(As::Table), Icon::Table, "As a table"));
        }
        if !crate::preview::is_picture(&name) {
            ways.push((Some(As::Picture), Icon::Eye, "As a picture"));
        }
        if !crate::player::plays(&name) {
            ways.push((Some(As::Video), Icon::Play, "As a video"));
        }
        if !crate::preview::is_zip(&name) {
            ways.push((Some(As::Zip), Icon::Columns, "As an Archive"));
        }
        if !ferry_core::diff::patch::is_patch(&name) {
            ways.push((Some(As::Patch), Icon::Compare, "As changes (a patch)"));
        }
        let mut sub = menu_box(t)
            .id("preview-sub")
            .children(ways.into_iter().enumerate().map(|(n, (how, i, label))| {
                menu_item(
                    ("m-preview-way", n),
                    i,
                    label,
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.preview_as(how, cx)
                    }),
                )
            }));
        // The column view opens a ZIP's folders as more columns; any file can be tried as one (an
        // EPUB, an Office file).
        if self.view == View::Columns && !crate::preview::is_zip(&name) {
            sub = sub.child(separator(t)).child(act_item(
                "m-as-zip",
                Icon::Columns,
                "As an Archive, in columns",
                "",
                true,
                Box::new(OpenAsZip),
                t,
                cx,
            ));
        }
        self.beside(trigger, sub)
    }

    /// Group by ▸: the ways to group, the one used ticked.
    fn group_menu(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        // The tree has no headings: grouping does nothing there.
        if self.tree_on() {
            return menu_item(
                "m-group-by",
                Icon::Group,
                "Group by",
                "›",
                false,
                theme(cx),
                |_, _, _| {},
            )
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                if *on && this.sub.is_some() {
                    this.sub = None;
                    cx.notify();
                }
            }))
            .into_any_element();
        }
        let trigger = self.sub_trigger("m-group-by", "group", Icon::Group, "Group by", cx);
        if self.sub != Some("group") {
            return trigger.into_any_element();
        }
        let t = theme(cx);
        let now = self.group;
        let sub = menu_box(t).id("group-sub").children(
            Group::ALL
                .into_iter()
                .filter(|g| self.can_tag() || *g != Group::Tags)
                .map(|g| {
                    menu_item(
                        ("m-group", g as usize),
                        if g == now { Icon::Check } else { Icon::Blank },
                        g.label(),
                        "",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            this.set_group(g, cx)
                        }),
                    )
                }),
        );
        self.beside(trigger, sub)
    }

    /// Run script ▸: the scripts, each run on what's picked with a click or tried (changing
    /// nothing) with the eye at its end, then Scripts… for the panel. The scripts open to the side
    /// from its chevron. A folder of scripts in the scripts folder is an item of its own, its
    /// scripts and folders in a submenu beside it, and so on down. With `at`, they run in that
    /// folder (a folder right-clicked alone) rather than on what's picked.
    fn script_menu(
        &self,
        id: &'static str,
        at: Option<String>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let trigger = self.sub_trigger(id, "script", Icon::FileText, "Run script", cx);
        if self.sub != Some("script") {
            self.script_open.borrow_mut().clear();
            return trigger.into_any_element();
        }
        // Scripts whose `--@menu` lines name what they're for show only for that.
        let picked: Vec<(String, bool)> = match &at {
            Some(dir) => vec![(ferry_core::device::basename(dir).to_string(), true)],
            None => self.chosen().into_iter().map(|e| (e.name, e.dir)).collect(),
        };
        let all: Vec<_> = crate::scripts::found(cx)
            .iter()
            .filter(|s| s.fits(&picked))
            .cloned()
            .collect();
        // A folder no longer there (the scripts were found again) closes, with those in it.
        let open = {
            let mut open = self.script_open.borrow_mut();
            while !open.is_empty() && !all.iter().any(|s| in_folder(&s.folder, &open)) {
                open.pop();
            }
            open.clone()
        };
        let run_at = at.clone();
        let close_deeper = |level: usize| {
            move |this: &mut Self, on: &bool, _: &mut Window, cx: &mut Context<Self>| {
                if *on && this.script_open.borrow().len() > level {
                    this.script_open.borrow_mut().truncate(level);
                    cx.notify();
                }
            }
        };
        let first = self
            .script_level(&all, &open, 0, &at, cx)
            .child(separator(t))
            .child(
                menu_item(
                    "m-scripts",
                    Icon::Settings,
                    "Scripts…",
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        cx.emit(PaneEvent::RunScript {
                            path: None,
                            trial: false,
                            at: at.clone(),
                        });
                        cx.notify();
                    }),
                )
                .on_hover(cx.listener(close_deeper(0))),
            );
        let trigger = self.beside(trigger, first);
        for level in 1..=open.len() {
            // Shown once the folder's item has been drawn, the next frame.
            let Some(place) = self.folder_room.borrow().get(&(level - 1)).copied() else {
                break;
            };
            let sub = self.script_level(&all, &open, level, &run_at, cx);
            let folder_at = self.folder_at.clone();
            let menu = placed_beside(
                place,
                sub,
                move |b| {
                    folder_at.borrow_mut().insert(level, b);
                },
                2 + level,
            );
            self.sub_drawn.borrow_mut().push(menu);
        }
        trigger
    }

    /// One submenu of Run script ▸: the folders, then the scripts, in the folder `open[..level]`
    /// (the scripts folder itself at level 0). `at` is where the scripts run, as in `script_menu`.
    fn script_level(
        &self,
        all: &[ferry_core::scripts::ScriptInfo],
        open: &[String],
        level: usize,
        at: &Option<String>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = theme(cx);
        let prefix = &open[..level];
        let mut folders: Vec<String> = vec![];
        let mut scripts = vec![];
        for (n, s) in all.iter().enumerate() {
            let parts: Vec<&str> = s.folder.split('/').filter(|p| !p.is_empty()).collect();
            if parts.len() < level || parts[..level].iter().zip(prefix).any(|(a, b)| a != b) {
                continue;
            }
            match parts.get(level) {
                None => scripts.push((n, s)),
                Some(f) if !folders.iter().any(|x| x == f) => folders.push(f.to_string()),
                Some(_) => {}
            }
        }
        folders.sort_by_key(|f| f.to_lowercase());
        let keys = &crate::settings::prefs_ref(cx).script_keys;
        let mut sub = menu_box(t)
            .max_h(px(420.))
            .id(("script-sub", level))
            .overflow_y_scroll()
            .wheel_on_axis();
        if folders.is_empty() && scripts.is_empty() {
            sub = sub.child(menu_item(
                "m-no-scripts",
                Icon::Blank,
                "No scripts yet",
                "",
                false,
                t,
                |_, _, _| {},
            ));
        }
        for f in folders {
            let is_open = open.get(level) == Some(&f);
            let next: Vec<String> = prefix.iter().cloned().chain([f.clone()]).collect();
            let (on_hover, on_click, on_chevron) = (next.clone(), next.clone(), next);
            let me = cx.entity().downgrade();
            let room = self.folder_room.clone();
            sub = sub.child(
                menu_item(
                    SharedString::from(format!("m-script-folder-{level}-{f}")),
                    Icon::Folder,
                    f.clone(),
                    "",
                    true,
                    t,
                    |_, _, _| {},
                )
                .relative()
                .when(is_open, |d| {
                    // Where it is, for its submenu to open beside it.
                    d.bg(t.hover_strong).child(
                        gpui::canvas(
                            move |b, window, _| {
                                let w = window.viewport_size().width;
                                room.borrow_mut().insert(level, (b, w));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                })
                .child(crate::widgets::submenu_button(
                    SharedString::from(format!("m-script-folder-sub-{level}-{f}")),
                    is_open,
                    t,
                    move |_, cx| {
                        let _ = me.update(cx, |this, cx| this.open_folder(&on_chevron, cx));
                    },
                ))
                .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                    if *on {
                        this.open_folder(&on_hover, cx);
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.open_folder(&on_click, cx))),
            );
        }
        for (n, s) in scripts {
            let key = keys.get(&s.path).map(|k| crate::keys::shown(k));
            let (run, try_) = (s.path.clone(), s.path.clone());
            let (run_at, try_at) = (at.clone(), at.clone());
            sub = sub.child(
                div()
                    .id(("m-run", n))
                    .named(gpui::Role::MenuItem, s.name.clone())
                    .reached()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2p5()
                    .pl_2()
                    .pr_1()
                    .h(px(crate::theme::size::CTL_MD))
                    .rounded(crate::theme::size::r8())
                    .hover(|s| s.bg(t.hover_strong))
                    .child(icon(Icon::FileText, t.muted))
                    .child(div().flex_1().min_w_0().truncate().child(s.name.clone()))
                    .children(key.map(|k| div().text_xs().text_color(t.subtle).child(k)))
                    .child(crate::widgets::icon_button(
                        ("m-try", n),
                        Icon::Eye,
                        "Try script: say what it would do, changing nothing",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.menu = None;
                            cx.emit(PaneEvent::RunScript {
                                path: Some(try_.clone()),
                                trial: true,
                                at: try_at.clone(),
                            });
                            cx.notify();
                        }),
                    ))
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        if *on && this.script_open.borrow().len() > level {
                            this.script_open.borrow_mut().truncate(level);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        cx.emit(PaneEvent::RunScript {
                            path: Some(run.clone()),
                            trial: false,
                            at: run_at.clone(),
                        });
                        cx.notify();
                    })),
            );
        }
        sub
    }

    /// Opens Run script's folder `path` (each folder from the scripts folder's own), closing
    /// any other.
    fn open_folder(&mut self, path: &[String], cx: &mut Context<Self>) {
        if self.script_open.borrow().as_slice() != path {
            *self.script_open.borrow_mut() = path.to_vec();
            cx.notify();
        }
    }

    /// The menu, and its open submenu beside it (`beside`).
    pub(super) fn context_menu(&self, cx: &mut Context<Self>) -> Option<Vec<gpui::AnyElement>> {
        self.sub_drawn.borrow_mut().clear();
        let (at, on_item) = self.menu?;
        let t = theme(cx);
        let one = self.selected.len() == 1;
        let one_file = one && self.chosen().first().is_some_and(|e| !e.dir);
        let one_book = one_file && self.chosen().first().is_some_and(|e| is_epub(&e.name));
        let one_packed = one_file
            && self
                .chosen()
                .first()
                .is_some_and(|e| ferry_core::preview::archive::packed::is_packed(&e.name));
        let one_list = one_file
            && self
                .chosen()
                .first()
                .is_some_and(|e| crate::db::is_list(&e.name));
        let pdfs = self.chosen_pdfs().len();
        let one_dir = match self.chosen().as_slice() {
            [e] if e.dir => Some(e.name.clone()),
            _ => None,
        };
        let (one_file, two) = match self.chosen().as_slice() {
            [e] => (!e.dir, false),
            [a, b] => (false, crate::preview::comparable(a, b)),
            _ => (false, false),
        };
        let mac = cfg!(target_os = "macos");
        // Inside a ZIP files can be changed, brought in and moved, but not converted there; inside
        // another archive, nothing. What can't be done isn't offered.
        let can_change = !ferry_core::inside::is_inside(&self.path);
        let can_edit = ferry_core::inside::fixed(&self.path).is_none();
        let item = |id: &'static str,
                    i: Icon,
                    label: &'static str,
                    keys: &'static str,
                    enabled: bool,
                    act: Box<dyn gpui::Action>,
                    cx: &mut Context<Self>|
         -> gpui::AnyElement {
            act_item(id, i, label, keys, enabled, act, t, cx)
                .on_hover(cx.listener(|this, on: &bool, _, cx| {
                    if *on && this.sub.is_some() {
                        this.sub = None;
                        cx.notify();
                    }
                }))
                .into_any_element()
        };
        let n = self.selected.len();
        let many = n > 1;
        let counted = |label: &str| -> SharedString {
            if many {
                format!("{label} {n} items").into()
            } else {
                label.to_string().into()
            }
        };
        let item_s = |id: &'static str,
                      i: Icon,
                      label: SharedString,
                      keys: &'static str,
                      enabled: bool,
                      act: Box<dyn gpui::Action>,
                      cx: &mut Context<Self>|
         -> gpui::AnyElement {
            act_item(id, i, label, keys, enabled, act, t, cx)
                .on_hover(cx.listener(|this, on: &bool, _, cx| {
                    if *on && this.sub.is_some() {
                        this.sub = None;
                        cx.notify();
                    }
                }))
                .into_any_element()
        };
        let facts = cx.try_global::<crate::app::MenuFacts>();
        let split = facts.is_some_and(|f| f.split);
        let several = facts.is_some_and(|f| f.several);
        let mut m = menu_box(t);
        if on_item {
            // Only what can be done with what's picked: an item that couldn't is left out, not
            // greyed (a folder has no Edit as text). `None` is a line between groups: opening it,
            // looking at or editing what's in it, copying and moving it, changing it, the rest,
            // and Delete.
            let mut parts: Vec<Option<gpui::AnyElement>> = Vec::new();
            // Open already opens in the default app what Ferry doesn't open itself: then the
            // default app isn't offered again (on Windows and Linux, it's Quick Look's place).
            let inside = one_file && self.chosen().first().is_some_and(|e| self.opens_inside(e));
            if one {
                parts.push(Some(item(
                    "m-open",
                    Icon::File,
                    "Open",
                    keys("↩", "Enter"),
                    true,
                    Box::new(Open),
                    cx,
                )));
            }
            if self.one_program().is_some() {
                parts.push(Some(item(
                    "m-as-archive",
                    Icon::Folder,
                    "Open as archive",
                    "",
                    true,
                    Box::new(OpenAsArchive),
                    cx,
                )));
            }
            if one_file {
                parts.push(Some(item(
                    "m-pane",
                    Icon::Split,
                    "Open in new pane",
                    "",
                    true,
                    Box::new(OpenInPane),
                    cx,
                )));
            }
            if two {
                parts.push(Some(item(
                    "m-compare-pane",
                    Icon::Compare,
                    "Compare in new pane",
                    "",
                    true,
                    Box::new(ComparePane),
                    cx,
                )));
            }
            if one_dir.is_some() {
                parts.push(Some(item(
                    "m-tab",
                    Icon::NewTab,
                    "Open in new tab",
                    "",
                    true,
                    Box::new(OpenInTab),
                    cx,
                )));
            }
            // Elsewhere than on a Mac, Quick Look opens the file in its default app.
            if inside {
                parts.push(Some(if mac {
                    item(
                        "m-in-app",
                        Icon::OpenOut,
                        "Open in default app",
                        "",
                        true,
                        Box::new(OpenInApp),
                        cx,
                    )
                } else {
                    item(
                        "m-look",
                        Icon::Preview,
                        QUICK_LOOK,
                        "",
                        true,
                        Box::new(QuickLook),
                        cx,
                    )
                }));
            }
            if one && self.found.is_some() {
                parts.push(Some(item(
                    "m-location",
                    Icon::Folder,
                    if one_dir.is_some() {
                        "Open folder location"
                    } else {
                        "Open file location"
                    },
                    "",
                    true,
                    Box::new(OpenLocation),
                    cx,
                )));
            }
            parts.push(None);
            if mac && one_file {
                parts.push(Some(item(
                    "m-look",
                    Icon::Preview,
                    QUICK_LOOK,
                    "",
                    true,
                    Box::new(QuickLook),
                    cx,
                )));
            }
            if one_file {
                parts.push(Some(self.preview_as_menu(cx)));
                parts.push(Some(item(
                    "m-edit",
                    Icon::Edit,
                    "Edit as text",
                    "",
                    true,
                    Box::new(EditText),
                    cx,
                )));
            }
            if one_book {
                parts.push(Some(item(
                    "m-read-book",
                    Icon::Book,
                    "Read and edit the book",
                    "",
                    true,
                    Box::new(ReadBook),
                    cx,
                )));
                parts.push(Some(item(
                    "m-check-book",
                    Icon::Check,
                    "Check the book",
                    "",
                    true,
                    Box::new(CheckBook),
                    cx,
                )));
            }
            parts.push(None);
            parts.push(Some(self.copy_menu(counted("Copy"), cx)));
            if can_edit {
                parts.push(Some(item_s(
                    "m-cut",
                    Icon::Cut,
                    counted("Cut"),
                    keys("⌘X", "Ctrl+X"),
                    true,
                    Box::new(Cut),
                    cx,
                )));
            }
            // One Paste: into the one folder picked, else into the folder shown, as from its
            // empty space (a list full of files may have none left to right-click).
            if self.can_paste && can_edit {
                parts.push(Some(match &one_dir {
                    Some(name) => item_s(
                        "m-paste-into",
                        Icon::Paste,
                        into_words(&self.paste_label, name).into(),
                        "",
                        true,
                        Box::new(PasteInto),
                        cx,
                    ),
                    None => item_s(
                        "m-paste-here",
                        Icon::Paste,
                        self.paste_label.clone(),
                        keys("⌘V", "Ctrl+V"),
                        true,
                        Box::new(Paste),
                        cx,
                    ),
                }));
            }
            // Only with a second pane to copy into.
            if split {
                parts.push(Some(item(
                    "m-to-other",
                    Icon::Copy,
                    "Copy to the other pane",
                    "F5",
                    true,
                    Box::new(CopyToOther),
                    cx,
                )));
                if can_edit {
                    parts.push(Some(item(
                        "m-move-other",
                        Icon::Move,
                        "Move to the other pane",
                        "F6",
                        true,
                        Box::new(MoveToOther),
                        cx,
                    )));
                }
            }
            parts.push(Some(item(
                "m-send-nearby",
                Icon::Desktop,
                SEND_NEARBY,
                "",
                true,
                Box::new(SendNearby),
                cx,
            )));
            if self.src != "pc" && one_file {
                parts.push(Some(item(
                    "m-download",
                    Icon::Save,
                    DOWNLOAD,
                    "",
                    true,
                    Box::new(Download),
                    cx,
                )));
            }
            parts.push(None);
            if can_edit && (one || self.found.is_none()) {
                parts.push(Some(item_s(
                    "m-rename",
                    Icon::Rename,
                    if many {
                        format!("Rename {n} items…").into()
                    } else {
                        "Rename…".into()
                    },
                    "F2",
                    true,
                    Box::new(Rename),
                    cx,
                )));
            }
            if self.zip_to_add_to().is_some() {
                parts.push(Some(item(
                    "m-merge",
                    Icon::FilePlus,
                    "Add from an archive…",
                    "",
                    true,
                    Box::new(MergeArchive),
                    cx,
                )));
            }
            if one_packed && can_change {
                parts.push(Some(item(
                    "m-to-zip",
                    Icon::FilePlus,
                    "Convert to ZIP",
                    "",
                    true,
                    Box::new(ConvertToZip),
                    cx,
                )));
            }
            if one_list && can_change {
                parts.push(Some(item(
                    "m-to-fsid",
                    Icon::FilePlus,
                    "Convert to Ferry index (.fsid)",
                    "",
                    true,
                    Box::new(ConvertToFsid),
                    cx,
                )));
            }
            let converts = !self.chosen_pictures().is_empty() || !self.chosen_media().is_empty();
            if converts && can_change && !self.dev.only_read() {
                parts.push(Some(item(
                    "m-convert",
                    Icon::FilePlus,
                    "Convert…",
                    "",
                    true,
                    Box::new(ConvertPictures),
                    cx,
                )));
            }
            if pdfs == 1 && can_change && !self.dev.only_read() {
                parts.push(Some(item(
                    "m-pdf-smaller",
                    Icon::Minify,
                    "Reduce file size…",
                    "",
                    true,
                    Box::new(ReducePdf),
                    cx,
                )));
            }
            if self.pdf_is_locked() && can_change && !self.dev.only_read() {
                parts.push(Some(item(
                    "m-pdf-unlock",
                    Icon::Unlock,
                    "Remove password…",
                    "",
                    true,
                    Box::new(UnlockPdf),
                    cx,
                )));
            }
            if pdfs > 1 && can_change && !self.dev.only_read() {
                parts.push(Some(item_s(
                    "m-pdf-merge",
                    Icon::FilePlus,
                    format!("Merge {pdfs} PDFs").into(),
                    "",
                    true,
                    Box::new(MergePdfs),
                    cx,
                )));
            }
            if self.can_archive() {
                parts.push(Some(item_s(
                    "m-archive-zip",
                    Icon::FilePlus,
                    if many {
                        format!("Archive {n} items…").into()
                    } else {
                        "Archive…".into()
                    },
                    "",
                    true,
                    Box::new(ArchiveAsZip),
                    cx,
                )));
            }
            // A folder right-clicked alone: its scripts run in it, as if it were open.
            let at = match self.chosen().as_slice() {
                [e] if e.dir => Some(e.path.clone()),
                _ => None,
            };
            if let Some(dir) = at
                .clone()
                .filter(|_| self.src == "pc" && !ferry_core::inside::is_inside(&self.path))
            {
                parts.push(Some(item(
                    "m-find-in-item",
                    Icon::Search,
                    "Find in folder…",
                    "",
                    true,
                    Box::new(crate::app::FindInDir(dir)),
                    cx,
                )));
            }
            #[cfg(feature = "fsd")]
            if let Some(dir) = &at {
                parts.push(self.code_item(dir, cx));
            }
            parts.push(Some(self.script_menu("m-script-item", at, cx)));
            parts.push(None);
            if one_dir.is_some() && !ferry_core::inside::is_inside(&self.path) {
                parts.push(Some(item(
                    "m-fav-item",
                    Icon::Star,
                    "Add to Favourites",
                    "",
                    true,
                    Box::new(AddFav),
                    cx,
                )));
            }
            if self.can_tag() {
                parts.push(Some(self.tags_menu(cx)));
            }
            if self.on_disk() && one {
                parts.push(Some(item(
                    "m-info",
                    Icon::Info,
                    PROPERTIES,
                    keys("⌘I", "Ctrl+I"),
                    true,
                    Box::new(GetInfo),
                    cx,
                )));
            }
            parts.push(None);
            if can_edit {
                parts.push(Some(
                    act_item_in(
                        "m-delete",
                        Icon::Trash,
                        if many {
                            format!("Delete {n} items…")
                        } else {
                            "Delete…".into()
                        },
                        keys("⌘⌫", "Delete"),
                        true,
                        true,
                        Box::new(Delete),
                        t,
                        cx,
                    )
                    .on_hover(cx.listener(|this, on: &bool, _, cx| {
                        if *on && this.sub.is_some() {
                            this.sub = None;
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
                ));
            }
            m = m.children(tidy(parts, || separator(t).into_any_element()));
        } else {
            // As an item's: putting things in the folder, how it's shown, working on what's in
            // it, the second pane, and the folder itself.
            let mut parts: Vec<Option<gpui::AnyElement>> = Vec::new();
            // A Search tab's results aren't a folder to make or paste things in, nor is
            // a folder inside an archive that's only read.
            if !self.is_search() && can_edit {
                parts.push(Some(item(
                    "m-new",
                    Icon::FolderPlus,
                    "New folder…",
                    keys("⇧⌘N", "Ctrl+Shift+N"),
                    true,
                    Box::new(NewFolder),
                    cx,
                )));
                parts.push(Some(item(
                    "m-new-file",
                    Icon::FileText,
                    "New text file…",
                    "",
                    true,
                    Box::new(NewTextFile),
                    cx,
                )));
                if self.takes_web() && !ferry_core::inside::is_inside(&self.path) {
                    parts.push(Some(item(
                        "m-from-web",
                        Icon::Cloud,
                        FROM_WEB,
                        "",
                        true,
                        Box::new(DownloadFromWeb),
                        cx,
                    )));
                }
            }
            if !can_change && self.zip_to_add_to().is_some() {
                parts.push(Some(item(
                    "m-merge-here",
                    Icon::FilePlus,
                    "Add from an archive…",
                    "",
                    true,
                    Box::new(MergeArchive),
                    cx,
                )));
            }
            if !self.is_search() && can_edit {
                parts.push(Some(item_s(
                    "m-paste",
                    Icon::Paste,
                    self.paste_label.clone(),
                    keys("⌘V", "Ctrl+V"),
                    true,
                    Box::new(Paste),
                    cx,
                )));
                if self.src != "pc" {
                    parts.push(Some(item(
                        "m-upload",
                        Icon::Upload,
                        "Upload files…",
                        "",
                        true,
                        Box::new(Upload),
                        cx,
                    )));
                }
            }
            parts.push(None);
            parts.push(Some(self.sort_menu(cx)));
            parts.push(Some(self.group_menu(cx)));
            parts.push(Some(item(
                "m-hidden",
                Icon::Eye,
                if self.hidden {
                    "Hide hidden files"
                } else {
                    "Show hidden files"
                },
                keys("⌘.", "Ctrl+."),
                true,
                Box::new(ToggleHidden),
                cx,
            )));
            parts.push(Some(item(
                "m-refresh",
                Icon::Refresh,
                if self.listed.is_some() {
                    "List these files again"
                } else if self.is_search() {
                    "Search again"
                } else {
                    "List again"
                },
                "",
                true,
                Box::new(Refresh),
                cx,
            )));
            parts.push(None);
            if can_edit {
                parts.push(Some(item(
                    "m-replace",
                    Icon::Replace,
                    "Find and replace in names…",
                    keys("⌘R", "Ctrl+R"),
                    !self.entries.is_empty() && self.found.is_none(),
                    Box::new(ReplaceNames),
                    cx,
                )));
            }
            if self.src == "pc" && !self.is_search() && !ferry_core::inside::is_inside(&self.path) {
                parts.push(Some(item(
                    "m-find-in",
                    Icon::Search,
                    "Find in folder…",
                    keys("⌥⌘F", "Ctrl+Alt+F"),
                    true,
                    Box::new(crate::app::FindInFolder),
                    cx,
                )));
            }
            #[cfg(feature = "fsd")]
            parts.push(self.code_item(&self.path, cx));
            parts.push(Some(item(
                "m-dupes",
                Icon::Copy,
                "Find duplicates…",
                "",
                true,
                Box::new(crate::app::FindDupes),
                cx,
            )));
            parts.push(Some(item(
                "m-similar",
                Icon::Grid,
                "Find similar pictures…",
                "",
                true,
                Box::new(crate::app::FindSimilarPictures),
                cx,
            )));
            if self.src == "pc" && !self.is_search() {
                parts.push(Some(item(
                    "m-space",
                    Icon::Drive,
                    "What takes space here",
                    "",
                    !ferry_core::inside::is_inside(&self.path),
                    Box::new(crate::app::ShowSpace),
                    cx,
                )));
                parts.push(Some(item(
                    "m-changes",
                    Icon::History,
                    "What changed here",
                    "",
                    !ferry_core::inside::is_inside(&self.path),
                    Box::new(crate::app::ShowChanges),
                    cx,
                )));
            }
            parts.push(Some(item(
                "m-import",
                Icon::ArrowDown,
                "Import photos from here…",
                "",
                true,
                Box::new(crate::app::ImportPhotos),
                cx,
            )));
            parts.push(Some(self.script_menu("m-script", None, cx)));
            parts.push(None);
            parts.push(Some(item(
                "m-split",
                Icon::Columns,
                if several {
                    "Close the other panes"
                } else {
                    "Split into two panes"
                },
                keys("⌘\\", "Ctrl+\\"),
                true,
                Box::new(crate::app::Split),
                cx,
            )));
            if several {
                parts.push(Some(item(
                    "m-close-pane",
                    Icon::Close,
                    "Close pane",
                    "",
                    true,
                    Box::new(crate::app::ClosePane),
                    cx,
                )));
            }
            // Only with a second pane to compare with.
            if split {
                parts.push(Some(item(
                    "m-compare",
                    Icon::Columns,
                    "Compare with the other pane",
                    "",
                    true,
                    Box::new(crate::app::CompareMarks),
                    cx,
                )));
                parts.push(Some(item(
                    "m-sync",
                    Icon::Copy,
                    "Sync to the other pane…",
                    "",
                    true,
                    Box::new(crate::app::SyncOther),
                    cx,
                )));
            }
            parts.push(None);
            parts.push(Some(item(
                "m-copy-here",
                Icon::Path,
                "Copy path",
                "",
                true,
                Box::new(CopyPath),
                cx,
            )));
            parts.push(Some(item(
                "m-fav",
                Icon::Star,
                "Add this folder to Favourites",
                "",
                !ferry_core::inside::is_inside(&self.path),
                Box::new(AddFav),
                cx,
            )));
            parts.push(Some(item(
                "m-info-here",
                Icon::Info,
                PROPERTIES,
                keys("⌘I", "Ctrl+I"),
                self.on_disk(),
                Box::new(GetInfo),
                cx,
            )));
            m = m.children(tidy(parts, || separator(t).into_any_element()));
        }
        let menu = deferred(
            anchored().position(at).snap_to_window().child(
                m.id("menu")
                    .role(gpui::Role::Menu)
                    .occlude()
                    .on_mouse_down_out(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        let open = this.script_open.borrow().len();
                        let in_sub = this.sub.is_some()
                            && this.sub_at.get().is_some_and(|b| b.contains(&ev.position));
                        let in_folder = this.sub == Some("script")
                            && this
                                .folder_at
                                .borrow()
                                .iter()
                                .any(|(l, b)| *l <= open && b.contains(&ev.position));
                        let in_sub = in_sub || in_folder;
                        if !in_sub {
                            this.menu = None;
                            cx.notify();
                        }
                    })),
            ),
        )
        .with_priority(1)
        .into_any_element();
        Some(
            std::iter::once(menu)
                .chain(self.sub_drawn.borrow_mut().drain(..))
                .collect(),
        )
    }
}

/// `sub`, a submenu of the item at `place` (its bounds and the window's width), drawn beside it:
/// to the right, or to the left when the window has no room there, moved up to stay in it, and
/// over everything (`priority`: a deeper submenu higher), so the menu's items after the item
/// don't paint over it. `at` is told where it is, so a click in it isn't outside the menu.
pub(crate) fn placed_beside(
    place: (gpui::Bounds<Pixels>, Pixels),
    sub: gpui::Stateful<gpui::Div>,
    at: impl Fn(gpui::Bounds<Pixels>) + 'static,
    priority: usize,
) -> gpui::AnyElement {
    /// As wide as a submenu is likely to be, to tell whether it fits on the right.
    const SUB_W: f32 = 240.;
    /// `menu_box`'s padding: the submenu's first item is level with the one opening it.
    const MENU_PAD: f32 = 2.;
    let (b, window_w) = place;
    let sub = sub.child(
        gpui::canvas(move |b, _, _| at(b), |_, _, _, _| {})
            .absolute()
            .size_full(),
    );
    // At the item's edge, over the menu's padding: no edge of the menu shows between them, so
    // the submenu reads as coming out of it.
    let left = b.right() + px(SUB_W + 8.) > window_w;
    let (point, corner) = if left {
        (
            gpui::point(b.left(), b.top() - px(MENU_PAD)),
            gpui::Anchor::TopRight,
        )
    } else {
        (
            gpui::point(b.right(), b.top() - px(MENU_PAD)),
            gpui::Anchor::TopLeft,
        )
    };
    deferred(
        anchored()
            .position(point)
            .anchor(corner)
            .snap_to_window_with_margin(px(8.))
            // The scripts' submenu scrolls when there are many.
            .child(crate::scrollbar::div(sub.occlude())),
    )
    .with_priority(priority)
    .into_any_element()
}

/// Whether a script in `folder` ("comics/old") is in the folder `open` (["comics"]) or one
/// inside it.
pub(super) fn in_folder(folder: &str, open: &[String]) -> bool {
    let mut parts = folder.split('/').filter(|p| !p.is_empty());
    open.iter().all(|o| parts.next() == Some(o.as_str()))
}

/// The menu's items with `None` made a line between groups: never two lines together, nor one
/// at the top or bottom, as a group may have nothing left in it.
pub(super) fn tidy<T>(parts: Vec<Option<T>>, line: impl Fn() -> T) -> Vec<T> {
    let mut out = Vec::new();
    let mut gap = false;
    for p in parts {
        match p {
            None => gap = !out.is_empty(),
            Some(item) => {
                if std::mem::take(&mut gap) {
                    out.push(line());
                }
                out.push(item);
            }
        }
    }
    out
}

/// A menu item that closes the menu and does `act` in the pane.
#[allow(clippy::too_many_arguments)]
fn act_item(
    id: &'static str,
    i: Icon,
    label: impl Into<SharedString>,
    keys: &'static str,
    enabled: bool,
    act: Box<dyn gpui::Action>,
    t: crate::theme::Theme,
    cx: &mut Context<Pane>,
) -> gpui::Stateful<gpui::Div> {
    act_item_in(id, i, label, keys, enabled, false, act, t, cx)
}

/// [`act_item`], red when what it does can't be taken back (`danger`).
#[allow(clippy::too_many_arguments)]
fn act_item_in(
    id: &'static str,
    i: Icon,
    label: impl Into<SharedString>,
    keys: &'static str,
    enabled: bool,
    danger: bool,
    act: Box<dyn gpui::Action>,
    t: crate::theme::Theme,
    cx: &mut Context<Pane>,
) -> gpui::Stateful<gpui::Div> {
    let on_click = cx.listener(move |this, _, window, cx| {
        this.menu = None;
        this.focus(window, cx);
        window.dispatch_action(act.boxed_clone(), cx);
        cx.notify();
    });
    if danger {
        crate::widgets::danger_menu_item(id, i, label, keys, enabled, t, on_click)
    } else {
        menu_item(id, i, label, keys, enabled, t, on_click)
    }
}

/// What Paste pastes, for its label: what was copied elsewhere since the app's last Copy, else the
/// app's own copied or cut files; and whether there's anything.
fn paste_label(cx: &App) -> (String, bool) {
    let facts = cx.try_global::<crate::app::MenuFacts>();
    let held = crate::app::system_held(cx);
    let clip = facts.and_then(|f| f.clip.as_ref());
    let nothing = Held::default();
    let wrote = facts.map_or(&nothing, |f| &f.wrote);
    let label = match (taken(&held, wrote, clip.is_some()), clip) {
        (Some(Taken::Files), _) => {
            let first = held.files.first().map(|p| ferry_core::device::basename(p));
            paste_words(first, held.files.len(), false)
        }
        (Some(Taken::Picture), _) => "Paste picture as a file".into(),
        (Some(Taken::Text), _) => "Paste text as a file".into(),
        (Some(Taken::Own), Some((first, n, moving))) => paste_words(Some(first), *n, *moving),
        _ => return (paste_words(None, 0, false), false),
    };
    (label, true)
}

/// Paste's words for pasting into the folder `name`: "Paste into “name”", or "Move into …"
/// after Cut (`label` is Paste's own, from `paste_words`).
fn into_words(label: &str, name: &str) -> String {
    let verb = label.split_whitespace().next().unwrap_or("Paste");
    format!("{verb} into “{name}”")
}

/// "Paste “name”", "Paste 3 items", or "Move …" after Cut.
fn paste_words(first: Option<&str>, n: usize, moving: bool) -> String {
    let verb = if moving { "Move" } else { "Paste" };
    match (n, first) {
        (1, Some(name)) => format!("{verb} “{name}”"),
        (0, _) => verb.to_string(),
        (n, _) => format!("{verb} {n} items"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_parts_groups_only_between_items() {
        let parts = vec![None, Some(1), None, None, Some(2), Some(3), None];
        assert_eq!(tidy(parts, || 0), [1, 0, 2, 3]);
        assert!(tidy::<u8>(vec![None, None], || 0).is_empty());
    }

    #[test]
    fn paste_says_what_it_pastes() {
        assert_eq!(paste_words(None, 0, false), "Paste");
        assert_eq!(paste_words(Some("a.txt"), 1, false), "Paste “a.txt”");
        assert_eq!(paste_words(Some("a.txt"), 3, false), "Paste 3 items");
        assert_eq!(paste_words(Some("a.txt"), 1, true), "Move “a.txt”");
        assert_eq!(into_words("Move “a.txt”", "Docs"), "Move into “Docs”");
        assert_eq!(into_words("Paste 3 items", "Docs"), "Paste into “Docs”");
    }
}
