//! The Developer view, in the sidebar's place: the kept database connections and the scripts.

use super::*;
use crate::scrollbar::WheelOnAxis;
use crate::sticky;
use crate::widgets::Named as _;

impl Ferry {
    /// ⌘2, as the activity bar's Developer: shown, or the sidebar hidden when it's what's shown
    /// already (as ⌘1 does for the files).
    pub(super) fn open_developer(&mut self, cx: &mut Context<Self>) {
        if self.tool_on(cx) == "developer" {
            self.sidebar_on = false;
        } else {
            self.dev_on = true;
            self.sidebar_on = true;
            self.panel = None;
            crate::scripts::find_again(cx);
            crate::file_editor::requests::find_again(cx);
        }
        cx.notify();
    }

    pub(super) fn developer(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let conns: Vec<(String, String)> = prefs(cx)
            .db_conns
            .iter()
            .map(|s| (s.title(), ferry_core::db::shown_name(&s.driver).to_string()))
            .collect();
        let keys = &crate::settings::prefs_ref(cx).script_keys;
        let scripts: Vec<(String, String, Option<String>)> = crate::scripts::found(cx)
            .iter()
            .map(|s| {
                let key = keys.get(&s.path).map(|k| crate::keys::shown(k));
                (s.full_name(), s.path.clone(), key)
            })
            .collect();
        let folded = crate::settings::prefs_ref(cx).side_folded.clone();
        // The databases whose trees are shown, for their menus.
        let mut trees: Vec<Entity<crate::db::DbView>> = vec![];

        let mut v = div()
            .id("developer")
            .role(gpui::Role::Group)
            .aria_label("Developer")
            .size_full()
            .flex()
            .flex_col()
            .bg(t.side)
            .pt_1()
            .pb_2()
            .overflow_y_scroll()
            .wheel_on_axis();
        let held = &self.dev_held;
        held.begin();

        // Databases: each kept connection connects on a click; right-clicked, it's changed,
        // copied or forgotten.
        let dbs_folded = folded.contains(DBS);
        let head = self.dev_head(
            DBS,
            "Databases",
            dbs_folded,
            true,
            icon_button(
                "dev-db-new",
                Icon::Plus,
                "New database connection",
                true,
                t,
                cx.listener(|this, _, _, cx| this.open_databases(None, cx)),
            )
            .into_any_element(),
            cx,
        );
        let mut body: Vec<gpui::AnyElement> = vec![];
        if !dbs_folded {
            if conns.is_empty() && self.dbs.is_empty() {
                body.push(hint("No connections yet", t).into_any_element());
            }
            let kept = prefs(cx).db_conns;
            for (i, (title, driver)) in conns.into_iter().enumerate() {
                let saved = kept[i].clone();
                let live = self.live_db(&saved);
                let picked =
                    self.db_pick.as_ref() == Some(&saved) || self.db_menu.is_some_and(|m| m.1 == i);
                let pick = saved.clone();
                let row = db_row(
                    ("dev-db", i),
                    title,
                    Some(driver),
                    live.as_ref()
                        .map(|(v, unfolded)| (v.entity_id(), *unfolded)),
                    picked,
                    t,
                    cx,
                )
                // A click picks it, and, connected, shows its tab; a double click connects.
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    this.db_pick = Some(pick.clone());
                    match this.live_db(&pick) {
                        Some((view, _)) => this.show_db(&view, window, cx),
                        None if ev.click_count() >= 2 => this.connect_db(i, window, cx),
                        None => {}
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        this.db_menu = Some((ev.position, i));
                        cx.notify();
                    }),
                );
                let mut tree = vec![];
                if let Some((view, true)) = live {
                    tree.push(db_tree(("dev-db-tree", i), &view, held, cx));
                    trees.push(view);
                }
                body.push(sticky::under(row, tree, px(0.), held));
            }
            // Databases open that aren't a kept connection's: files, and connections changed
            // since. A click shows the pane they're in.
            for (n, d) in self.dbs.iter().enumerate() {
                let Some(view) = d.view.upgrade() else {
                    continue;
                };
                if d.from
                    .as_ref()
                    .is_some_and(|f| prefs_ref_conns(cx).contains(f))
                {
                    continue;
                }
                let name = view.read(cx).name();
                let shown = view.clone();
                let row = db_row(
                    ("dev-db-open", n),
                    name,
                    Some(if d.from.is_some() { "open" } else { "file" }.into()),
                    Some((view.entity_id(), d.unfolded)),
                    false,
                    t,
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| this.show_db(&shown, window, cx)))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.db_menu = None;
                        this.script_menu = None;
                        this.open_db_menu = Some((ev.position, n));
                        cx.notify();
                    }),
                );
                let mut tree = vec![];
                if d.unfolded {
                    tree.push(db_tree(("dev-db-open-tree", n), &view, held, cx));
                    trees.push(view);
                }
                body.push(sticky::under(row, tree, px(0.), held));
            }
        }
        v = v.child(sticky::under(head, body, px(0.), held));

        // Scripts: a click shows one in the Editor's preview tab; right-clicked, it's run on what's picked in the active
        // pane, or tried (changing nothing).
        let scripts_folded = folded.contains(SCRIPTS);
        let head = self.dev_head(
            SCRIPTS,
            "Scripts",
            scripts_folded,
            false,
            icon_button(
                // Not SCRIPTS, the heading's id: the two would share a click, and the gear
                // folded the section rather than opening Settings.
                "dev-scripts-settings",
                Icon::Settings,
                "Script settings: the scripts folder, places and shortcuts",
                true,
                t,
                cx.listener(|this, _, window, cx| {
                    this.open_settings_at(Some(crate::settings::SettingsAt::Scripts), window, cx)
                }),
            )
            .into_any_element(),
            cx,
        );
        let mut body: Vec<gpui::AnyElement> = vec![];
        if !scripts_folded {
            if scripts.is_empty() {
                body.push(hint("No scripts yet.", t).into_any_element());
            }
            for (n, (name, path, key)) in scripts.into_iter().enumerate() {
                let (show, menu) = (path.clone(), path);
                let r = row(("dev-script", n), Icon::FileText, name, key, t)
                    .tooltip(|_, cx| {
                        crate::widgets::Tip::view(
                            "Show it in the preview tab; right-click to run it".into(),
                            cx,
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_script(show.clone(), window, cx)
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.db_menu = None;
                            this.script_menu = Some((ev.position, menu.clone()));
                            cx.notify();
                        }),
                    );
                body.push(r.into_any_element());
            }
        }
        // The line over a heading isn't kept at the top with it.
        v = v.child(sticky::under(head, body, px(1.), held));
        // Requests: the request files in the requests folder; a click edits one, where ⌘↵
        // sends the request at the cursor.
        let requests_folded = folded.contains(REQUESTS);
        let head = self.dev_head(
            REQUESTS,
            "Requests",
            requests_folded,
            false,
            icon_button(
                "dev-requests-new",
                Icon::Plus,
                "New request file",
                true,
                t,
                cx.listener(|this, _, _, cx| this.new_request_file(cx)),
            )
            .into_any_element(),
            cx,
        );
        let mut body: Vec<gpui::AnyElement> = vec![];
        if !requests_folded {
            let found = crate::file_editor::requests::files(cx).to_vec();
            if found.is_empty() {
                body.push(hint("No request files yet. + makes one.", t).into_any_element());
            }
            for (n, f) in found.into_iter().enumerate() {
                let path = f.path.clone();
                let r = row(
                    ("dev-request", n),
                    Icon::FileText,
                    f.name,
                    Some(f.format.name().to_string()),
                    t,
                )
                .tooltip(|_, cx| {
                    crate::widgets::Tip::view(
                        "Edit it; there ⌘↵ sends the request at the cursor".into(),
                        cx,
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let pane = this.files_pane(cx);
                    pane.update(cx, |p, cx| p.edit_file(path.clone(), cx));
                }));
                body.push(r.into_any_element());
            }
        }
        v = v.child(sticky::under(head, body, px(1.), held));
        // The menus go beside the list, not in it: in a list scrolled down GPUI moves what's
        // drawn over everything up by as much, so they opened at the window's top.
        let db_menus: Vec<gpui::AnyElement> = trees
            .iter()
            .filter_map(|view| view.update(cx, |v, cx| v.side_menu(cx)))
            .collect();
        div()
            .size_full()
            .child(crate::scrollbar::div_with(v, &held.scroll))
            .children(db_menus)
            .children(self.db_menu(cx).map(IntoElement::into_any_element))
            .children(self.open_db_menu(cx).map(IntoElement::into_any_element))
            .children(self.script_menu(cx).map(IntoElement::into_any_element))
            .into_any_element()
    }

    /// Makes a new request file in the requests folder and edits it.
    fn new_request_file(&mut self, cx: &mut Context<Self>) {
        match ferry_core::api::new_file(&ferry_core::platform::requests_dir()) {
            Ok(path) => {
                crate::file_editor::requests::find_again(cx);
                let pane = self.files_pane(cx);
                pane.update(cx, |p, cx| p.edit_file(path, cx));
            }
            Err(e) => self.active_pane().update(cx, |p, cx| p.tell(e, true, cx)),
        }
        cx.notify();
    }

    /// Shows the script at `path` in the Editor's preview tab (in place of the file previewed
    /// there), in a tab on its folder: the one there is, else a new one. It isn't run.
    fn show_script(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let dir = dirname(&path);
        let at = self.tabs.iter().enumerate().find_map(|(side, tabs)| {
            tabs.iter()
                .position(|p| Self::shows(p, "pc", &dir, cx))
                .map(|i| (side, i))
        });
        let pane = match at {
            Some((side, i)) => {
                self.show_tab(side, i, window, cx);
                self.tabs[side][i].clone()
            }
            None => self.open_tab(Some(("pc".into(), dir)), window, cx),
        };
        pane.update(cx, |p, cx| p.preview_file(path, cx));
    }

    /// A script's menu: show it, run it on what's picked in the active pane, or try it.
    fn script_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, path) = self.script_menu.clone()?;
        let t = theme(cx);
        let (p1, p2, p3) = (path.clone(), path.clone(), path);
        let m = crate::widgets::menu_box(t)
            .child(crate::widgets::menu_item(
                "dev-script-show",
                Icon::FileText,
                "Show",
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    this.script_menu = None;
                    this.show_script(p1.clone(), window, cx);
                    cx.notify();
                }),
            ))
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "dev-script-run",
                Icon::Play,
                "Run on what's picked",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.script_menu = None;
                    this.open_scripts_running(Some((p2.clone(), false)), cx);
                    cx.notify();
                }),
            ))
            .child(crate::widgets::menu_item(
                "dev-script-try",
                Icon::Eye,
                "Try: say what it would do, changing nothing",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.script_menu = None;
                    this.open_scripts_running(Some((p3.clone(), true)), cx);
                    cx.notify();
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("dev-script-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.script_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }

    /// A section's heading, as the folders' sidebar has them: its name folds it away, and its
    /// button shows while the pointer is over it.
    fn dev_head(
        &self,
        key: &'static str,
        title: &'static str,
        folded: bool,
        first: bool,
        button: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let group = SharedString::from(format!("dev-head-{key}"));
        div()
            .flex()
            .flex_row()
            .items_center()
            .mx(px(super::sidebar::SIDE_MX))
            .when(!first, |d| d.mt_1().border_t_1().border_color(t.line))
            .relative()
            .group(group.clone())
            .child(
                super::sidebar::fold_title(SharedString::from(key), title.into(), folded, t)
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
            .child(super::sidebar::on_hover(group, button, t))
            .into_any_element()
    }

    /// A kept connection's menu: Connect (or, connected, show it), Change, Duplicate and Forget.
    fn db_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, i) = self.db_menu?;
        let t = theme(cx);
        let item = |id: &'static str,
                    ic: Icon,
                    label: &'static str,
                    cx: &mut Context<Self>,
                    f: fn(&mut Self, usize, &mut Window, &mut Context<Self>)| {
            crate::widgets::menu_item(
                id,
                ic,
                label,
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    this.db_menu = None;
                    f(this, i, window, cx);
                    cx.notify();
                }),
            )
        };
        let live = prefs(cx)
            .db_conns
            .get(i)
            .is_some_and(|s| self.live_db(s).is_some());
        let m = crate::widgets::menu_box(t)
            .child(item(
                "dev-db-connect",
                Icon::Plug,
                if live { "Show" } else { "Connect" },
                cx,
                |this, i, window, cx| this.connect_db(i, window, cx),
            ))
            .when(live, |m| {
                m.child(item(
                    "dev-db-disconnect",
                    Icon::Unplug,
                    "Disconnect",
                    cx,
                    |this, i, window, cx| this.disconnect_db(i, window, cx),
                ))
            })
            .child(crate::widgets::separator(t))
            .child(item(
                "dev-db-edit",
                Icon::Edit,
                "Change…",
                cx,
                |this, i, _, cx| this.open_databases(Some((i, false)), cx),
            ))
            .child(item(
                "dev-db-dup",
                Icon::Copy,
                "Duplicate",
                cx,
                |this, i, _, cx| this.duplicate_db(i, cx),
            ))
            .child(crate::widgets::separator(t))
            .child(crate::widgets::danger_menu_item(
                "dev-db-forget",
                Icon::Trash,
                "Forget…",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.db_menu = None;
                    this.ask_forget_db(i, cx);
                    cx.notify();
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("dev-db-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.db_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }

    /// The menu of database `dbs[n]`, open but not a kept connection: show it, or keep its
    /// connection.
    fn open_db_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, n) = self.open_db_menu?;
        let view = self.dbs.get(n)?.view.upgrade()?;
        let t = theme(cx);
        let can_keep = self.keepable(n, cx).is_some();
        let shown = view.clone();
        let m = crate::widgets::menu_box(t)
            .child(crate::widgets::menu_item(
                "dev-db-open-show",
                Icon::Plug,
                "Show",
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    this.open_db_menu = None;
                    this.show_db(&shown, window, cx);
                    cx.notify();
                }),
            ))
            .child(crate::widgets::menu_item(
                "dev-db-open-keep",
                Icon::Save,
                "Save connection",
                "",
                can_keep,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.open_db_menu = None;
                    this.keep_open_db(n, cx);
                    cx.notify();
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("dev-db-open-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.open_db_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }

    /// The connection `dbs[n]` would be kept as: the one it was connected with (changed in the
    /// list since), else its file's; None when there's none, or it's kept already.
    fn keepable(&self, n: usize, cx: &App) -> Option<crate::db::connect::Saved> {
        let d = self.dbs.get(n)?;
        let saved = match &d.from {
            Some(from) => from.clone(),
            None => d.view.upgrade()?.read(cx).as_saved()?,
        };
        (!prefs_ref_conns(cx).contains(&saved)).then_some(saved)
    }

    /// Keeps the connection of database `dbs[n]` with the others, listed with them from now on.
    fn keep_open_db(&mut self, n: usize, cx: &mut Context<Self>) {
        let Some(saved) = self.keepable(n, cx) else {
            return;
        };
        let mut list = prefs(cx).db_conns;
        crate::db::connect::keep_new(&mut list, saved.clone());
        self.keep_dbs(list, cx);
        if let Some(d) = self.dbs.get_mut(n) {
            d.from = Some(saved);
        }
        cx.notify();
    }

    /// Lists the database `view` open in a pane, under kept connection `from` (None: a file),
    /// with its tree shown, and shows the Developer view, where its tree is.
    /// The kept connection database view `v` was opened from, if it was.
    pub(super) fn db_from(
        &self,
        v: &Entity<crate::db::DbView>,
    ) -> Option<crate::db::connect::Saved> {
        self.dbs
            .iter()
            .find(|d| d.view.entity_id() == v.entity_id())
            .and_then(|d| d.from.clone())
    }

    pub(super) fn track_db(
        &mut self,
        from: Option<crate::db::connect::Saved>,
        view: Entity<crate::db::DbView>,
        cx: &mut Context<Self>,
    ) {
        let id = view.entity_id();
        if self.dbs.iter().any(|d| d.view.entity_id() == id) {
            return;
        }
        // Another view of the connection, still open after it was lost, isn't its now.
        if from.is_some() {
            for d in &mut self.dbs {
                if d.from == from {
                    d.from = None;
                }
            }
        }
        let subs = [
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.observe_release(&view, move |this, _, cx| {
                this.dbs.retain(|d| d.view.entity_id() != id);
                cx.notify();
            }),
            cx.subscribe(
                &view,
                move |this, _, ev: &crate::db::DbEvent, cx| match ev {
                    crate::db::DbEvent::SqlDir(dir) => this.keep_sql_dir(id, dir.clone(), cx),
                    crate::db::DbEvent::Show(path) => this.show_in_tab(path.clone(), cx),
                    crate::db::DbEvent::Reveal => this.reveal_db(id, cx),
                    crate::db::DbEvent::Close => {}
                },
            ),
        ];
        self.dbs.push(OpenDb {
            from,
            view: view.downgrade(),
            unfolded: true,
            _subs: subs,
        });
        self.dev_on = true;
        self.sidebar_on = true;
        cx.notify();
    }

    /// The view open for kept connection `saved`, and whether its tree is shown.
    fn live_db(
        &self,
        saved: &crate::db::connect::Saved,
    ) -> Option<(Entity<crate::db::DbView>, bool)> {
        self.dbs
            .iter()
            .filter(|d| d.from.as_ref() == Some(saved))
            .find_map(|d| Some((d.view.upgrade()?, d.unfolded)))
    }

    /// Shows or hides the tree of the database `id` under its row.
    fn fold_db(&mut self, id: gpui::EntityId, cx: &mut Context<Self>) {
        if let Some(d) = self.dbs.iter_mut().find(|d| d.view.entity_id() == id) {
            d.unfolded = !d.unfolded;
        }
        cx.notify();
    }

    /// The side and tab of the pane showing database `view`.
    pub(super) fn db_pane(
        &self,
        view: &Entity<crate::db::DbView>,
        cx: &gpui::App,
    ) -> Option<(usize, usize)> {
        self.tabs.iter().enumerate().find_map(|(side, tabs)| {
            tabs.iter()
                .position(|p| p.read(cx).db_view() == Some(view))
                .map(|tab| (side, tab))
        })
    }

    /// Brings the pane showing database `view` forward, and its tree.
    fn show_db(
        &mut self,
        view: &Entity<crate::db::DbView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = view.entity_id();
        if let Some(d) = self.dbs.iter_mut().find(|d| d.view.entity_id() == id) {
            d.unfolded = true;
        }
        self.panel = None;
        if let Some((side, tab)) = self.db_pane(view, cx) {
            if self.tab_on.get(side) != Some(&tab) {
                self.show_tab(side, tab, window, cx);
            }
            self.activate(side, window, cx);
        }
        cx.notify();
    }

    /// Brings database `id`'s pane forward, from a click in its tree (in the sidebar, the
    /// pane may be behind another tab).
    fn reveal_db(&mut self, id: gpui::EntityId, cx: &mut Context<Self>) {
        let Some(view) = self
            .dbs
            .iter()
            .find(|d| d.view.entity_id() == id)
            .and_then(|d| d.view.upgrade())
        else {
            return;
        };
        let (handle, me) = (self.window, cx.entity());
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                me.update(cx, |this, cx| this.show_db(&view, window, cx))
            });
        });
    }

    /// Tab `pane` lets its database go: out of the Developer list too, which would otherwise
    /// keep it (and its connection) alive by drawing it.
    pub(super) fn let_db_go(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        if let Some(id) = pane.read(cx).db_view().map(|v| v.entity_id()) {
            self.dbs.retain(|d| d.view.entity_id() != id);
        }
        pane.update(cx, |p, cx| p.drop_db(cx));
        cx.notify();
    }

    /// Show in Ferry: the computer's file or folder `path` picked in a new tab, its folder's,
    /// as the database stays in its own.
    fn show_in_tab(&mut self, path: String, cx: &mut Context<Self>) {
        let dir = dirname(&path);
        let (handle, me) = (self.window, cx.entity());
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                me.update(cx, |this, cx| {
                    let tab = this.open_tab(Some(("pc".into(), dir)), window, cx);
                    tab.update(cx, |p, cx| p.show_file("pc", path, cx));
                })
            });
        });
    }

    /// Disconnect, from kept connection `i`'s menu: its database closed where it's shown, as
    /// its × does, which lets the connection go. A script not saved is shown instead.
    fn disconnect_db(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = prefs(cx).db_conns.get(i).cloned() else {
            return;
        };
        let Some((view, _)) = self.live_db(&saved) else {
            return;
        };
        if view.read(cx).unsaved(cx) {
            self.show_db(&view, window, cx);
        }
        view.update(cx, |v, cx| v.close(cx));
    }

    /// Connect, from kept connection `i`'s menu. Already connected, it's shown again rather
    /// than connected again: unless the connection was lost meanwhile, which is asked off the
    /// UI thread, as the server may be slow to say.
    fn connect_db(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = prefs(cx).db_conns.get(i).cloned() else {
            return;
        };
        self.db_pick = Some(saved.clone());
        let live = self
            .live_db(&saved)
            .and_then(|(v, _)| Some((v.read(cx).session()?, v)));
        let Some((session, view)) = live else {
            self.open_databases(Some((i, true)), cx);
            return;
        };
        self.show_db(&view, window, cx);
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move { session.tree(&[]).is_ok() })
                .await;
            if ok {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                // Where it's kept now: the list may have changed meanwhile.
                let Some(i) = prefs(cx).db_conns.iter().position(|s| *s == saved) else {
                    return;
                };
                this.active_pane().update(cx, |p, cx| {
                    p.tell(
                        format!(
                            "The connection to “{}” was lost: connecting again.",
                            saved.title()
                        ),
                        false,
                        cx,
                    )
                });
                this.open_databases(Some((i, true)), cx);
            });
        })
        .detach();
    }

    /// Keeps the database connections `list`, in the settings and in the database panel when
    /// it's shown.
    fn keep_dbs(&mut self, list: Vec<crate::db::connect::Saved>, cx: &mut Context<Self>) {
        let mut p = prefs(cx);
        p.db_conns = list;
        cx.set_global(p);
        self.remember(cx);
    }

    /// Keeps `dir` as the scripts' folder of the connection database view `id` is from, when
    /// it's from a kept one.
    fn keep_sql_dir(&mut self, id: gpui::EntityId, dir: String, cx: &mut Context<Self>) {
        let Some(d) = self.dbs.iter_mut().find(|d| d.view.entity_id() == id) else {
            return;
        };
        let Some(from) = d.from.clone() else {
            return;
        };
        let mut list = prefs(cx).db_conns;
        let Some(kept) = list.iter_mut().find(|s| **s == from) else {
            return;
        };
        kept.sql_dir = dir;
        d.from = Some(kept.clone());
        if self.db_pick.as_ref() == Some(&from) {
            self.db_pick = Some(kept.clone());
        }
        self.keep_dbs(list, cx);
        cx.notify();
    }

    /// A copy of kept connection `i`, after it, shown in the database panel to change.
    fn duplicate_db(&mut self, i: usize, cx: &mut Context<Self>) {
        let mut list = prefs(cx).db_conns;
        if crate::db::connect::duplicate_in(&mut list, i) {
            self.keep_dbs(list, cx);
            self.open_databases(Some((i + 1, false)), cx);
        }
    }

    /// Forgets kept connection `i` and, when no other connection uses it, its password.
    fn forget_db(&mut self, i: usize, cx: &mut Context<Self>) {
        let mut list = prefs(cx).db_conns;
        if crate::db::connect::forget_in(&mut list, i, cx).is_none() {
            return;
        }
        self.keep_dbs(list.clone(), cx);
        let shown = self.db_form.as_ref().map(|f| f.0.clone());
        if let Some(v) = shown {
            v.update(cx, |v, cx| v.forgot(i, list, cx));
        }
        cx.notify();
    }

    /// Asks before forgetting database connection `i` and its saved password.
    fn ask_forget_db(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(title) = prefs(cx).db_conns.get(i).map(|c| c.title()) else {
            return;
        };
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            format!("Forget the connection “{title}”?"),
            "Its saved password is deleted too, unless another connection uses it.",
            "Forget",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.forget_db(i, cx));
            },
        )
        .icon(Icon::Trash)
        .show(cx);
    }
}

/// The sections' keys among the sidebar's folded ones.
const DBS: &str = "dev-databases";
const SCRIPTS: &str = "dev-scripts";
const REQUESTS: &str = "dev-requests";

fn hint(text: &'static str, t: Theme) -> impl IntoElement {
    div()
        .pl(super::sidebar::side_note_pl())
        .pr_3()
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
        .button_named(name.clone())
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .mx(px(super::sidebar::SIDE_MX))
        .pl(super::sidebar::side_icon_pl(1))
        .pr_2()
        .h(px(crate::theme::size::row()))
        .rounded(crate::theme::size::r8())
        .hover(|s| s.bg(t.hover))
        .active(|s| s.bg(t.hover_strong))
        .cursor_pointer()
        .child(icon(i, t.subtle))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .children(note.map(|n| div().flex_none().text_xs().text_color(t.subtle).child(n)))
}

/// A database open in a pane, as the Developer view lists it.
pub(super) struct OpenDb {
    /// The kept connection it's from, as it was kept when connected; None: a file.
    pub(super) from: Option<crate::db::connect::Saved>,
    pub(super) view: gpui::WeakEntity<crate::db::DbView>,
    /// Its tree is shown under it.
    unfolded: bool,
    _subs: [Subscription; 3],
}

fn prefs_ref_conns(cx: &gpui::App) -> &[crate::db::connect::Saved] {
    &crate::settings::prefs_ref(cx).db_conns
}

/// A database's row (its icon under the section's name, or its twisty when it has one): a
/// twisty when it's open (`fold`: which view, and whether its tree is
/// shown), its name and driver; `picked`, it's highlighted.
fn db_row(
    id: impl Into<gpui::ElementId>,
    name: String,
    note: Option<String>,
    fold: Option<(gpui::EntityId, bool)>,
    picked: bool,
    t: Theme,
    cx: &mut Context<Ferry>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .button_named(name.clone())
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .mx(px(super::sidebar::SIDE_MX))
        .pl(if fold.is_some() {
            super::sidebar::side_pl(1)
        } else {
            super::sidebar::side_icon_pl(1)
        })
        .pr_2()
        .h(px(crate::theme::size::row()))
        .rounded(crate::theme::size::r8())
        .when(picked, |d| d.bg(t.selected_idle))
        .when(!picked, |d| d.hover(|s| s.bg(t.hover)))
        .active(|s| s.bg(t.hover_strong))
        .cursor_pointer()
        .when_some(fold, |d, (view, open)| {
            let tip = if open {
                "Hide its tables"
            } else {
                "Show its tables"
            };
            d.child(
                div()
                    .id("twisty")
                    .fold_named(tip, open)
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(crate::theme::size::r4())
                    .child(crate::widgets::sized_icon(
                        if open { Icon::Down } else { Icon::Right },
                        12.,
                        t.muted,
                    ))
                    .hover(|s| s.bg(t.hover_strong))
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.fold_db(view, cx)
                    })),
            )
        })
        .child(icon(
            Icon::Database,
            if fold.is_some() { t.accent } else { t.subtle },
        ))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .children(note.map(|n| div().flex_none().text_xs().text_color(t.subtle).child(n)))
        .when(fold.is_some(), |d| {
            d.child(
                div()
                    .id("db-live")
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(t.ok)
                    .tooltip(|_, cx| crate::widgets::Tip::view("Connected".into(), cx)),
            )
        })
}

/// Database `view`'s tree, under its row.
fn db_tree(
    id: impl Into<gpui::ElementId>,
    view: &Entity<crate::db::DbView>,
    held: &sticky::Held,
    cx: &mut Context<Ferry>,
) -> gpui::AnyElement {
    // Its rows' twisties under the database's icon (the tree's own rows start 8 px in).
    let rows = view.update(cx, |v, cx| v.side_rows(0, cx));
    div()
        .id(id)
        .flex()
        .flex_col()
        .pl(px(super::sidebar::side_at(2) - 8.))
        .children(sticky::nest(rows, held))
        .into_any_element()
}
