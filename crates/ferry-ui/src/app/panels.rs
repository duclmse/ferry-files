//! The panels shown in place of the panes, and Settings and the database connection dialog: Run script, Find duplicates, Import photos, Rename several.

use super::*;

impl Ferry {
    pub(super) fn show_panel(
        &mut self,
        view: gpui::AnyView,
        sub: Subscription,
        cx: &mut Context<Self>,
    ) {
        self.panel = Some(Panel {
            view,
            tool: "",
            _sub: sub,
        });
        cx.notify();
    }

    /// Renaming several items at once, chosen in a pane showing `at`.
    pub(super) fn open_batch(
        &mut self,
        src: String,
        at: String,
        items: Vec<ferry_core::device::Entry>,
        names: Vec<String>,
        find: &str,
        cx: &mut Context<Self>,
    ) {
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => {
                self.active_pane().update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let v = cx.new(|cx| {
            let mut v = BatchView::new(src, dev, items, &at, names, cx);
            v.find_words(find, cx);
            v
        });
        let sub = cx.subscribe(&v, move |this, _, ev: &BatchEvent, cx| match ev {
            BatchEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            BatchEvent::Done {
                src,
                what,
                undo,
                error,
            } => {
                this.panel = None;
                // The pane they were chosen in, which may show them in folders open in its tree,
                // and those showing their folders.
                let mut dirs = vec![(src.clone(), at.clone())];
                if let Some(u) = undo {
                    this.favs_follow(u, false, cx);
                    this.did(what.clone(), u.clone());
                    dirs.extend(u.folders());
                }
                this.reload_any(&dirs, cx);
                let (words, bad) = match error {
                    None => (format!("{what}."), false),
                    Some(e) => (format!("{what}, then: {e}"), true),
                };
                this.active_pane()
                    .update(cx, |p, cx| p.tell(words, bad, cx));
                cx.notify();
            }
        });
        self.show_panel(v.into(), sub, cx);
    }

    /// Connect to a database server; what's opened shows in a tab of its own. `at`: a kept
    /// connection to show, and whether to connect with it at once.
    pub(super) fn open_databases(&mut self, at: Option<(usize, bool)>, cx: &mut Context<Self>) {
        let saved = prefs(cx).db_conns;
        let mac = self.st.pc.clone();
        let v = cx.new(|cx| {
            let mut v = crate::db::connect::ConnectView::new(mac, saved, cx);
            if let Some((i, connect)) = at {
                v.open_saved(i, connect, cx);
            }
            v
        });
        let sub = cx.subscribe(&v, |this, _, ev: &crate::db::connect::ConnectEvent, cx| {
            use crate::db::connect::ConnectEvent as E;
            match ev {
                E::Close => {
                    this.db_form = None;
                    cx.notify();
                }
                E::Kept(list) => {
                    let mut p = prefs(cx);
                    p.db_conns = list.clone();
                    cx.set_global(p);
                    this.remember(cx);
                }
                E::Opened {
                    session,
                    allow,
                    title,
                    driver,
                    saved,
                } => {
                    this.db_form = None;
                    // Connected again after losing it: in the pane that showed it.
                    let pane = this
                        .dbs
                        .iter()
                        .filter(|d| d.from.as_ref() == Some(saved))
                        .find_map(|d| d.view.upgrade())
                        .and_then(|v| this.db_pane(&v, cx))
                        .and_then(|(side, tab)| this.tabs.get(side)?.get(tab).cloned())
                        .unwrap_or_else(|| this.add_tab(cx));
                    let (s, a, t, d) = (session.clone(), *allow, title.clone(), driver.clone());
                    let dir = saved.scripts_dir();
                    pane.update(cx, |p, cx| p.open_db_session(s, a, t, d, dir, cx));
                    if let Some(v) = pane.read(cx).db_view().cloned() {
                        this.track_db(Some(saved.clone()), v, cx);
                    }
                    this.db_pick = Some(saved.clone());
                    cx.notify();
                }
            }
        });
        self.db_form = Some((v, sub));
        cx.notify();
        self.tool("developer");
    }

    /// Run script, on what's picked in the active pane.
    pub(super) fn open_scripts(&mut self, cx: &mut Context<Self>) {
        self.open_scripts_running(None, cx)
    }

    /// Run script, running the script at `run` (a shortcut's) on what's picked straight away.
    pub(super) fn open_scripts_running(
        &mut self,
        run: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) {
        self.open_scripts_in(run, None, cx)
    }

    /// As `open_scripts_running`, in the folder `at` (a folder right-clicked alone) with nothing
    /// picked, when given. In a Search tab with nothing picked, on its results.
    pub(super) fn open_scripts_in(
        &mut self,
        run: Option<(String, bool)>,
        at: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let act = self.active_pane();
        let (src, dir, what) = {
            let p = act.read(cx);
            match at {
                Some(at) => (p.src.clone(), at, Ok((vec![], None))),
                None => (p.src.clone(), p.path.clone(), p.script_items()),
            }
        };
        let (items, searched) = match what {
            Ok(w) => w,
            Err(e) => {
                act.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => {
                act.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let on = crate::scripts::run::RunOn {
            src,
            on: ferry_core::scripts::On {
                dev,
                dir,
                items,
                searched,
            },
        };
        // A script asked for runs straight away, in the pane; else the panel picks one.
        if let Some((path, trial)) = run {
            self.run_script(path, trial, on, cx);
            return;
        }
        let v = cx.new(|cx| ScriptsView::new(on, cx));
        let sub = cx.subscribe(&v, |this, _, ev: &ScriptsEvent, cx| match ev {
            ScriptsEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            ScriptsEvent::Edit(path) => {
                this.panel = None;
                let pane = this.files_pane(cx);
                pane.update(cx, |p, cx| p.edit_file(path.clone(), cx));
                cx.notify();
            }
            ScriptsEvent::Run { path, trial, on } => {
                this.panel = None;
                this.run_script(path.clone(), *trial, on.clone(), cx);
                cx.notify();
            }
            ScriptsEvent::Places(places) => {
                let mut p = prefs(cx);
                p.script_places = places.clone();
                cx.set_global(p);
                this.remember(cx);
            }
        });
        self.show_panel(v.into(), sub, cx);
    }

    /// Runs (with `trial`, tries) the script at `path` on `on`, its log in a sheet at the bottom
    /// of the active pane.
    pub(super) fn run_script(
        &mut self,
        path: String,
        trial: bool,
        on: crate::scripts::run::RunOn,
        cx: &mut Context<Self>,
    ) {
        let run = cx.new(|cx| crate::scripts::run::ScriptRun::start(on, path, trial, cx));
        self.active_pane()
            .update(cx, |p, cx| p.show_script_run(run, cx));
    }

    /// Find duplicates or similar pictures, in the active pane's folder and the other pane's.
    /// Find duplicates or Find similar pictures, in a tab of its own: the one open, if there is.
    pub(super) fn open_dupes(
        &mut self,
        look: crate::dupes::Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.tabs.iter().enumerate().find_map(|(side, tabs)| {
            let at = tabs.iter().position(|p| {
                p.read(cx)
                    .dupes_view()
                    .is_some_and(|v| v.read(cx).look() == look)
            })?;
            Some((side, at))
        });
        if let Some((side, at)) = open {
            self.show_tab(side, at, window, cx);
            return;
        }
        let act = self.active_pane();
        let mut folders = vec![Self::place_of(&act, cx)];
        for p in &self.panes {
            let pl = Self::place_of(p, cx);
            if !folders.iter().any(|f| f.0 == pl.0 && f.1 == pl.1) {
                folders.push(pl);
            }
        }
        let hidden = act.read(cx).hidden();
        let st = self.st.clone();
        let v = cx.new(|cx| DupesView::new(st, folders, hidden, look, cx));
        v.update(cx, |v, cx| v.show_last(cx));
        let sub = cx.subscribe_in(
            &v,
            window,
            |this, v, ev: &DupesEvent, window, cx| match ev {
                DupesEvent::Close => {
                    // Later: closing the tab drops this subscription, which is running.
                    let (handle, me, v) = (this.window, cx.entity(), v.clone());
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            me.update(cx, |this, cx| this.close_dupes(&v, window, cx))
                        });
                    });
                }
                DupesEvent::Show { src, path } => {
                    // Beside the results: the other side's folder, else a new tab.
                    let other = this.panes.iter().position(|p| {
                        let p = p.read(cx);
                        p.kind() == crate::pane::TabKind::Files && !p.covered(cx)
                    });
                    let pane = match other {
                        Some(side) => {
                            this.activate(side, window, cx);
                            this.panes[side].clone()
                        }
                        None => this.add_tab(cx),
                    };
                    pane.update(cx, |p, cx| p.show_file(src, path.clone(), cx));
                    cx.notify();
                }
                DupesEvent::ShowInTab { src, path } => {
                    let dir = ferry_core::device::dirname(path);
                    let tab = this.open_tab(Some((src.clone(), dir)), window, cx);
                    tab.update(cx, |p, cx| p.show_file(src, path.clone(), cx));
                    cx.notify();
                }
                DupesEvent::Changed { src, dir } => this.reload(src, dir, cx),
                DupesEvent::Did(what, u) => this.did(what.clone(), u.clone()),
            },
        );
        let (src, dir) = {
            let p = act.read(cx);
            (p.src.clone(), p.path.clone())
        };
        let tab = self.open_tab(Some((src, dir)), window, cx);
        tab.update(cx, |p, cx| p.show_dupes(v, sub, cx));
        tab.update(cx, |p, cx| p.focus(window, cx));
    }

    /// Closes the tab of Find duplicates' results `v`; the last tab shows its folder instead.
    fn close_dupes(
        &mut self,
        v: &gpui::Entity<DupesView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.tabs.iter().enumerate().find_map(|(side, tabs)| {
            let tab = tabs
                .iter()
                .position(|p| p.read(cx).dupes_view() == Some(v))?;
            Some((side, tab))
        });
        let Some((side, tab)) = at else { return };
        if self.tabs[side].len() > 1 || self.panes.len() > 1 {
            self.close_tab_at(side, tab, window, cx);
        } else {
            let pane = self.tabs[side][tab].clone();
            pane.update(cx, |p, cx| p.drop_dupes(cx));
        }
    }

    /// Find in folder, over the project `dir` (else the active pane's folder) is in, in a tab of
    /// its own: the one open for it, if there is.
    pub(super) fn open_find_in(
        &mut self,
        dir: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let act = self.active_pane();
        let (src, at, hidden) = {
            let p = act.read(cx);
            // From Find in folder itself: the same one again.
            if dir.is_none()
                && let Some(v) = p.find_in_view().cloned()
            {
                v.update(cx, |v, cx| v.focus_text(window, cx));
                return;
            }
            (p.src.clone(), p.path.clone(), p.hidden())
        };
        let dir = dir.unwrap_or(at);
        if src != "pc"
            || ferry_core::inside::is_inside(&dir)
            || ferry_core::platform::lists_drives(&dir)
        {
            let why = format!(
                "Find in folder looks only in folders on {}. Go to one, then try again.",
                ferry_core::platform::COMPUTER
            );
            act.update(cx, |p, cx| p.tell(why, true, cx));
            return;
        }
        let root = ferry_core::find_in::project(&dir);
        let open = self.tabs.iter().enumerate().find_map(|(side, tabs)| {
            let at = tabs.iter().position(|p| {
                p.read(cx)
                    .find_in_view()
                    .is_some_and(|v| v.read(cx).root() == root)
            })?;
            Some((side, at))
        });
        if let Some((side, at)) = open {
            self.show_tab(side, at, window, cx);
            let pane = self.tabs[side][at].clone();
            pane.update(cx, |p, cx| p.focus(window, cx));
            return;
        }
        let v = cx.new(|cx| FindInView::new(root.clone(), hidden, window, cx));
        let sub = cx.subscribe_in(&v, window, Self::find_in_event);
        let tab = self.open_tab(Some((src, dir)), window, cx);
        tab.update(cx, |p, cx| p.show_find_in(v, sub, cx));
        tab.update(cx, |p, cx| p.focus(window, cx));
    }

    fn find_in_event(
        &mut self,
        v: &gpui::Entity<FindInView>,
        ev: &FindInEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            FindInEvent::Close => {
                // Later: closing the tab drops the subscription, which is running.
                let (handle, me, v) = (self.window, cx.entity(), v.clone());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        me.update(cx, |this, cx| this.close_find_in(&v, window, cx))
                    });
                });
            }
            FindInEvent::Search => {
                let top = format!("{}/", v.read(cx).root().trim_end_matches('/'));
                let mut unsaved = HashMap::new();
                for (side, tab) in self.all_tabs() {
                    for (path, text) in self.tabs[side][tab].read(cx).unsaved_texts(cx) {
                        if let Some(rel) = path.strip_prefix(&top) {
                            unsaved.insert(rel.to_string(), text);
                        }
                    }
                }
                v.update(cx, |v, cx| v.run(unsaved, cx));
            }
            FindInEvent::Replace => self.ask_replace(v, cx),
            #[cfg(feature = "fsd")]
            FindInEvent::Index => {
                let root = v.read(cx).root().to_string();
                v.update(cx, |v, cx| v.offered(cx));
                self.index_code(root, cx);
            }
            FindInEvent::Open { path, line, cols } => {
                let root = v.read(cx).root().to_string();
                self.open_found(v, &root, path.clone(), (*line, cols.clone()), window, cx);
            }
            FindInEvent::OpenDocument { path, look } => {
                self.open_found_document(v, path.clone(), look.clone(), window, cx);
            }
        }
    }

    /// Shows a document Find in folder `v` found, in the preview: of the computer's files beside
    /// the results, else of a tab with some, else of a new one.
    fn open_found_document(
        &mut self,
        v: &gpui::Entity<FindInView>,
        path: String,
        look: crate::find_in::Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files =
            |p: &Pane| p.kind() == crate::pane::TabKind::Files && !p.covered(cx) && p.src == "pc";
        let all = self.all_tabs();
        let mine = all
            .iter()
            .find(|&&(side, tab)| self.tabs[side][tab].read(cx).find_in_view() == Some(v))
            .map(|at| at.0);
        let beside = (0..self.panes.len())
            .find(|&side| Some(side) != mine && files(self.panes[side].read(cx)))
            .map(|side| (side, self.tab_on[side]));
        let at = beside.or_else(|| {
            all.iter()
                .copied()
                .find(|&(side, tab)| files(self.tabs[side][tab].read(cx)))
        });
        let pane = match at {
            Some((side, tab)) => {
                self.show_tab(side, tab, window, cx);
                self.tabs[side][tab].clone()
            }
            None => self.add_tab(cx),
        };
        pane.update(cx, |p, cx| p.show_document(path, look, cx));
        cx.notify();
    }

    /// Opens a line Find in folder `v` found: in the tab that has the file open, else the
    /// computer's files beside the results, else a tab already in the Editor, else a new one.
    fn open_found(
        &mut self,
        v: &gpui::Entity<FindInView>,
        root: &str,
        path: String,
        (line, cols): (usize, std::ops::Range<usize>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let all = self.all_tabs();
        let of = |f: &dyn Fn(usize, &Pane) -> bool| {
            all.iter()
                .copied()
                .find(|&(side, tab)| f(side, self.tabs[side][tab].read(cx)))
        };
        let mine = of(&|_, p| p.find_in_view() == Some(v)).map(|(side, _)| side);
        let files = |p: &Pane| p.kind() == crate::pane::TabKind::Files && !p.covered(cx);
        let beside = (0..self.panes.len()).find(|&side| {
            let p = self.panes[side].read(cx);
            Some(side) != mine && files(p) && p.src == "pc"
        });
        let at = of(&|_, p| files(p) && p.has_open(&path, cx))
            .or_else(|| beside.map(|side| (side, self.tab_on[side])))
            .or_else(|| of(&|_, p| files(p) && p.src == "pc" && p.view == crate::pane::View::Code));
        let pane = match at {
            Some((side, tab)) => {
                self.show_tab(side, tab, window, cx);
                self.tabs[side][tab].clone()
            }
            None => self.add_tab(cx),
        };
        pane.update(cx, |p, cx| p.open_line(root, path, line, cols, cx));
        cx.notify();
    }

    /// Closes Find in folder `v`'s tab; the last tab shows its folder instead.
    pub(super) fn close_find_in(
        &mut self,
        v: &gpui::Entity<FindInView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.tabs.iter().enumerate().find_map(|(side, tabs)| {
            let tab = tabs
                .iter()
                .position(|p| p.read(cx).find_in_view() == Some(v))?;
            Some((side, tab))
        });
        let Some((side, tab)) = at else { return };
        if self.tabs[side].len() > 1 || self.panes.len() > 1 {
            self.close_tab_at(side, tab, window, cx);
        } else {
            let pane = self.tabs[side][tab].clone();
            pane.update(cx, |p, cx| p.drop_find_in(cx));
            pane.update(cx, |p, cx| p.focus(window, cx));
        }
    }

    /// What takes space in the active pane's folder, on the computer.
    pub(super) fn open_space(&mut self, cx: &mut Context<Self>) {
        let act = self.active_pane();
        let (src, dir) = {
            let p = act.read(cx);
            (p.src.clone(), p.path.clone())
        };
        if src != "pc" || ferry_core::inside::is_inside(&dir) {
            let words = format!(
                "What takes space can be seen in {}'s folders only.",
                ferry_core::platform::COMPUTER
            );
            act.update(cx, |p, cx| p.tell(words, true, cx));
            return;
        }
        let v = cx.new(|cx| crate::space::SpaceView::new(dir, cx));
        let sub = cx.subscribe(&v, |this, _, ev: &crate::space::SpaceEvent, cx| match ev {
            crate::space::SpaceEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            crate::space::SpaceEvent::Prefs => this.remember(cx),
            crate::space::SpaceEvent::Show(path) => {
                this.panel = None;
                let pane = this.files_pane(cx);
                pane.update(cx, |p, cx| p.show_file("pc", path.clone(), cx));
                cx.notify();
            }
        });
        self.show_panel(v.into(), sub, cx);
    }

    /// What Ferry Service saw change in the active pane's folder, on the computer.
    pub(super) fn open_changes(&mut self, cx: &mut Context<Self>) {
        let act = self.active_pane();
        let (src, dir) = {
            let p = act.read(cx);
            (p.src.clone(), p.path.clone())
        };
        if src != "pc" || ferry_core::inside::is_inside(&dir) {
            let words = format!(
                "What changed can be seen in {}'s folders only.",
                ferry_core::platform::COMPUTER
            );
            act.update(cx, |p, cx| p.tell(words, true, cx));
            return;
        }
        let v = cx.new(|cx| crate::changes::ChangesView::new(dir, cx));
        let sub = cx.subscribe(
            &v,
            |this, _, ev: &crate::changes::ChangesEvent, cx| match ev {
                crate::changes::ChangesEvent::Close => {
                    this.panel = None;
                    cx.notify();
                }
                crate::changes::ChangesEvent::Show(path) => {
                    this.panel = None;
                    let pane = this.files_pane(cx);
                    pane.update(cx, |p, cx| p.show_file("pc", path.clone(), cx));
                    cx.notify();
                }
            },
        );
        self.show_panel(v.into(), sub, cx);
    }

    /// Import photos from the active pane's folder into the other pane's, or Pictures.
    pub(super) fn open_import(&mut self, cx: &mut Context<Self>) {
        let act = self.active_pane();
        let from = Self::place_of(&act, cx);
        let mut targets = vec![];
        for p in &self.panes {
            let pl = Self::place_of(p, cx);
            if !(pl.0 == from.0 && pl.1 == from.1) && !targets.contains(&pl) {
                targets.push(pl);
            }
        }
        let pics = (
            "pc".to_string(),
            ferry_core::device::join(&places::home(), "Pictures"),
            self.st.pc.label(),
        );
        if !targets
            .iter()
            .any(|t: &(String, String, String)| t.0 == pics.0 && t.1 == pics.1)
            && !(pics.0 == from.0 && pics.1 == from.1)
        {
            targets.push(pics);
        }
        let pattern = prefs(cx).import_pattern;
        let v = cx.new(|_| ImportView::new(from, targets, &pattern));
        let sub = cx.subscribe(&v, |this, _, ev: &ImportEvent, cx| match ev {
            ImportEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            ImportEvent::Start {
                from,
                to,
                pattern,
                moving,
            } => {
                this.panel = None;
                let mut p = prefs(cx);
                p.import_pattern = pattern.to_string();
                cx.set_global(p);
                this.remember(cx);
                this.import(from.clone(), to.clone(), pattern, *moving, cx);
            }
        });
        self.show_panel(v.into(), sub, cx);
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_at(None, window, cx);
    }

    /// Closes Settings, and the active pane has the keyboard again.
    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.take().is_some() {
            self.active_pane().update(cx, |x, cx| x.focus(window, cx));
            cx.notify();
        }
    }

    /// Settings, a dialog over the window, at the Keyboard section with `keys` (?).
    pub(super) fn open_settings_at(
        &mut self,
        at: Option<crate::settings::SettingsAt>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((v, _)) = &self.settings {
            // Already open: the section asked for, and the keyboard.
            let v = v.clone();
            if let Some(at) = at {
                v.update(cx, |s, cx| {
                    s.show_at(at, cx);
                    cx.notify();
                });
            }
            window.focus(&gpui::Focusable::focus_handle(v.read(cx), cx), cx);
            return;
        }
        let me = cx.entity().downgrade();
        let v = cx.new(|cx| {
            let mut s = SettingsView::new(cx);
            s.with_servers(std::rc::Rc::new({
                let me = me.clone();
                move |cx| {
                    me.upgrade()
                        .map(|f| f.read(cx).server_rows())
                        .unwrap_or_default()
                }
            }));
            s.with_records(
                self.st.clone(),
                std::rc::Rc::new(move |cx| {
                    me.upgrade().map(|f| f.read(cx).past()).unwrap_or_default()
                }),
            );
            if let Some(at) = at {
                s.show_at(at, cx);
            }
            s
        });
        let sub = cx.subscribe_in(
            &v,
            window,
            |this, _, ev: &SettingsEvent, window, cx| match ev {
                SettingsEvent::Close => this.close_settings(window, cx),
                SettingsEvent::Changed(p) => {
                    let handle = this.window;
                    let p = p.clone();
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            cx.set_global(look(&p, window.appearance()));
                            cx.refresh_windows();
                        });
                    });
                    this.remember(cx);
                }
                SettingsEvent::EditServer(id, address) => {
                    let (id, address) = (id.clone(), address.clone());
                    let (handle, me) = (this.window, cx.entity().downgrade());
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            let _ =
                                me.update(cx, |this, cx| this.open_form(id, address, window, cx));
                        });
                    });
                }
                SettingsEvent::RemoveServer(id) => this.remove_server(id.clone(), cx),
                SettingsEvent::Edit(path) => {
                    this.close_settings(window, cx);
                    let pane = this.files_pane(cx);
                    pane.update(cx, |p, cx| p.edit_file(path.clone(), cx));
                }
                SettingsEvent::Restored { src, dir } => {
                    for p in this.every() {
                        let (src, dir) = (src.clone(), dir.clone());
                        p.update(cx, |p, cx| {
                            if p.lists(&src, &dir) {
                                p.load(cx);
                            }
                        });
                    }
                }
                SettingsEvent::Undo(i) => {
                    this.undo_at(*i, cx);
                    if let Some((v, _)) = &this.settings {
                        v.update(cx, |_, cx| cx.notify());
                    }
                }
                SettingsEvent::Redo(i) => {
                    this.redo_at(*i, cx);
                    if let Some((v, _)) = &this.settings {
                        v.update(cx, |_, cx| cx.notify());
                    }
                }
                SettingsEvent::ShowFolder(path) => {
                    this.close_settings(window, cx);
                    let pane = this.files_pane(cx);
                    pane.update(cx, |p, cx| p.show_from_settings(path.clone(), cx));
                    pane.update(cx, |x, cx| x.focus(window, cx));
                }
            },
        );
        window.focus(&gpui::Focusable::focus_handle(v.read(cx), cx), cx);
        self.settings = Some((v, sub));
        cx.notify();
    }
}
