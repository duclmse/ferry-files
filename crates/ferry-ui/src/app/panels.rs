//! The panels shown in place of the panes, and Settings: Databases, the Library, Run script, Find duplicates, Import photos, Rename several.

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

    /// Renaming several items at once.
    pub(super) fn open_batch(
        &mut self,
        src: String,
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
            let mut v = BatchView::new(src, dev, items, names, cx);
            v.find_words(find, cx);
            v
        });
        let sub = cx.subscribe(&v, |this, _, ev: &BatchEvent, cx| match ev {
            BatchEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            BatchEvent::Done {
                src,
                dir,
                what,
                undo,
                error,
            } => {
                this.panel = None;
                if let Some(u) = undo {
                    this.undos.push((what.clone(), u.clone()));
                }
                this.reload(src, dir, cx);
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

    /// Connect to a database server; what's opened shows in the active pane. `at`: a kept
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
                    this.panel = None;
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
                    this.panel = None;
                    // Connected again after losing it: in the pane that showed it.
                    let pane = this
                        .dbs
                        .iter()
                        .filter(|d| d.from.as_ref() == Some(saved))
                        .find_map(|d| d.view.upgrade())
                        .and_then(|v| this.db_pane(&v, cx))
                        .and_then(|(side, tab)| this.tabs.get(side)?.get(tab).cloned())
                        .unwrap_or_else(|| this.active_pane());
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
        self.show_panel(v.into(), sub, cx);
        self.tool("developer");
    }

    /// The Library: the books under the active pane's folder.
    pub(super) fn open_library(&mut self, cx: &mut Context<Self>) {
        let act = self.active_pane();
        let (src, dir, hidden) = {
            let p = act.read(cx);
            (p.src.clone(), p.path.clone(), p.hidden())
        };
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => {
                act.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let s2 = src.clone();
        let v = cx.new(|cx| crate::books::LibraryView::new(src, dev, dir, hidden, cx));
        let sub = cx.subscribe(
            &v,
            move |this, _, ev: &crate::books::LibraryEvent, cx| match ev {
                crate::books::LibraryEvent::Close => {
                    this.panel = None;
                    cx.notify();
                }
                crate::books::LibraryEvent::Open(e) => {
                    this.panel = None;
                    let pane = this.active_pane();
                    let (src, path) = (s2.clone(), e.path.clone());
                    pane.update(cx, |p, cx| {
                        p.go(&src, ferry_core::device::dirname(&path), cx);
                        p.open_book(path, cx);
                    });
                    cx.notify();
                }
                crate::books::LibraryEvent::Changed(dir) => this.reload(&s2, dir, cx),
            },
        );
        self.show_panel(v.into(), sub, cx);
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
    /// picked, when given.
    pub(super) fn open_scripts_in(
        &mut self,
        run: Option<(String, bool)>,
        at: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let act = self.active_pane();
        let (src, dir, items) = {
            let p = act.read(cx);
            match at {
                Some(at) => (p.src.clone(), at, vec![]),
                None => (p.src.clone(), p.path.clone(), p.chosen_paths()),
            }
        };
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => {
                act.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        // A script asked for runs straight away, in the pane; else the panel picks one.
        if let Some((path, trial)) = run {
            let on = crate::script_run::RunOn {
                src,
                dev,
                dir,
                items,
            };
            self.run_script(path, trial, on, cx);
            return;
        }
        let v = cx.new(|cx| ScriptsView::new(src, dev, dir, items, cx));
        let sub = cx.subscribe(&v, |this, _, ev: &ScriptsEvent, cx| match ev {
            ScriptsEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            ScriptsEvent::Edit(path) => {
                this.panel = None;
                let pane = this.active_pane();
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
        on: crate::script_run::RunOn,
        cx: &mut Context<Self>,
    ) {
        let run = cx.new(|cx| crate::script_run::ScriptRun::start(on, path, trial, cx));
        self.active_pane()
            .update(cx, |p, cx| p.show_script_run(run, cx));
    }

    /// Find duplicates, in the active pane's folder and the other pane's.
    pub(super) fn open_dupes(&mut self, cx: &mut Context<Self>) {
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
        let v = cx.new(|_| DupesView::new(st, folders, hidden));
        let sub = cx.subscribe(&v, |this, _, ev: &DupesEvent, cx| match ev {
            DupesEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            DupesEvent::Show { src, path } => {
                this.panel = None;
                let pane = this.active_pane();
                pane.update(cx, |p, cx| p.show_file(src, path.clone(), cx));
                cx.notify();
            }
            DupesEvent::Changed { src, dir } => this.reload(src, dir, cx),
            DupesEvent::Did(what, u) => this.undos.push((what.clone(), u.clone())),
        });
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
            self.active_pane().read(cx).focus(window);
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
            window.focus(&gpui::Focusable::focus_handle(v.read(cx), cx));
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
                    me.upgrade()
                        .map(|f| f.read(cx).undos.iter().map(|(w, _)| w.clone()).collect())
                        .unwrap_or_default()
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
                    let pane = this.active_pane();
                    pane.update(cx, |p, cx| p.edit_file(path.clone(), cx));
                }
                SettingsEvent::Restored { src, dir } => {
                    for p in this.every() {
                        let (src, dir) = (src.clone(), dir.clone());
                        p.update(cx, |p, cx| {
                            if p.src == src && p.path == dir {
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
                SettingsEvent::ShowFolder(path) => {
                    this.close_settings(window, cx);
                    let pane = this.active_pane();
                    pane.update(cx, |p, cx| p.show_from_settings(path.clone(), cx));
                    pane.read(cx).focus(window);
                }
            },
        );
        window.focus(&gpui::Focusable::focus_handle(v.read(cx), cx));
        self.settings = Some((v, sub));
        cx.notify();
    }
}
