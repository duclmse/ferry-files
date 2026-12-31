//! The command palette's choices, and opening it.

use super::*;

impl Ferry {
    /// Looks for devices and disks again now.
    pub(super) fn look_again(&mut self, cx: &mut Context<Self>) {
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { (connect::look(&st), connect::connections(&st)) })
                .await;
            let _ = this.update(cx, |this, cx| this.found(found.0, found.1, cx));
        })
        .detach();
    }

    /// What the palette offers: the actions, then the places to go.
    pub(super) fn choices(&self, cx: &mut Context<Self>) -> Vec<Choice> {
        use crate::pane as p;
        let k = crate::pane::keys;
        let act = |group: &'static str,
                   label: &str,
                   keys: &'static str,
                   a: Box<dyn gpui::Action>| Choice {
            group,
            label: label.to_string(),
            keys,
            cmd: Cmd::Act(a),
        };
        let mut out = vec![
            act("Here", "Open", k("↩", "Enter"), Box::new(p::Open)),
            act("Here", "Rename…", "F2", Box::new(p::Rename)),
            act(
                "Here",
                "New folder…",
                k("⇧⌘N", "Ctrl+Shift+N"),
                Box::new(p::NewFolder),
            ),
            act("Here", "New text file…", "", Box::new(p::NewTextFile)),
            act("Here", "Delete…", k("⌘⌫", "Delete"), Box::new(p::Delete)),
            act(
                "Here",
                "Delete permanently…",
                k("⇧⌫", "Shift+Delete"),
                Box::new(p::DeleteForever),
            ),
            act("Here", "Copy", k("⌘C", "Ctrl+C"), Box::new(p::Copy)),
            act("Here", "Cut", k("⌘X", "Ctrl+X"), Box::new(p::Cut)),
            act("Here", "Paste", k("⌘V", "Ctrl+V"), Box::new(p::Paste)),
            act(
                "Here",
                "Copy to the other pane",
                "F5",
                Box::new(p::CopyToOther),
            ),
            act(
                "Here",
                "Move to the other pane",
                "F6",
                Box::new(p::MoveToOther),
            ),
            act("Here", p::SEND_NEARBY, "", Box::new(p::SendNearby)),
            act("Here", p::FROM_WEB, "", Box::new(p::DownloadFromWeb)),
            act(
                "Here",
                "Select all",
                k("⌘A", "Ctrl+A"),
                Box::new(p::SelectAll),
            ),
            act("Here", "Edit as text", "", Box::new(p::EditText)),
            act("Here", "Open as archive", "", Box::new(p::OpenAsArchive)),
            act("Here", "Open as video", "", Box::new(p::OpenAsVideo)),
            act("Here", "Open in a new tab", "", Box::new(p::OpenInTab)),
            act("Here", "Open in a new pane", "", Box::new(p::OpenInPane)),
            act(
                "Here",
                "Compare in a new pane",
                "",
                Box::new(p::ComparePane),
            ),
            act("Here", "Add to Favourites", "", Box::new(p::AddFav)),
            act("Here", "List again", "", Box::new(p::Refresh)),
            act("Here", crate::pane::QUICK_LOOK, "", Box::new(p::QuickLook)),
            act("Here", "Open in default app", "", Box::new(p::OpenInApp)),
            act(
                "Here",
                "Find and replace in names…",
                k("⌘R", "Ctrl+R"),
                Box::new(p::ReplaceNames),
            ),
            act(
                "Here",
                "Find in folder…",
                k("⌥⌘F", "Ctrl+Alt+F"),
                Box::new(FindInFolder),
            ),
            act(
                "Here",
                "Add to this ZIP from an archive…",
                "",
                Box::new(p::MergeArchive),
            ),
            act("Here", "Copy name", "", Box::new(p::CopyName)),
            act("Sort by", "Name", "", Box::new(p::SortByName)),
            act("Sort by", "Kind", "", Box::new(p::SortByKind)),
            act("Sort by", "Date modified", "", Box::new(p::SortByDate)),
            act("Sort by", "Size", "", Box::new(p::SortBySize)),
            act("Sort by", "Tags", "", Box::new(p::SortByTags)),
            act("Sort by", "Ascending", "", Box::new(p::SortAscending)),
            act("Sort by", "Descending", "", Box::new(p::SortDescending)),
            act("Here", "Copy path", "", Box::new(p::CopyPath)),
            act(
                "Here",
                crate::pane::PROPERTIES,
                k("⌘I", "Ctrl+I"),
                Box::new(p::GetInfo),
            ),
            act(
                "Here",
                "Filter or search",
                k("⌘F", "Ctrl+F"),
                Box::new(p::Find),
            ),
            act(
                "Here",
                "Type a path",
                k("⌘L", "Ctrl+L"),
                Box::new(p::TypePath),
            ),
            act(
                "Here",
                "Show or hide hidden files",
                k("⌘.", "Ctrl+."),
                Box::new(p::ToggleHidden),
            ),
            act(
                "Here",
                "Show or hide the preview",
                k("⌘P", "Ctrl+P"),
                Box::new(p::TogglePreview),
            ),
            act(
                "Here",
                "Show as a list",
                k("⇧⌘1", "Ctrl+Shift+1"),
                Box::new(p::ViewList),
            ),
            act(
                "Here",
                "Show as thumbnails",
                k("⇧⌘2", "Ctrl+Shift+2"),
                Box::new(p::ViewThumbs),
            ),
            act(
                "Here",
                "Show as columns",
                k("⇧⌘3", "Ctrl+Shift+3"),
                Box::new(p::ViewColumns),
            ),
            act(
                "Here",
                "Show as code (the Editor)",
                k("⇧⌘4", "Ctrl+Shift+4"),
                Box::new(p::ViewCode),
            ),
            act(
                "Here",
                "Next change since the last commit",
                "F7",
                Box::new(crate::editor::NextChange),
            ),
            act(
                "Here",
                "Previous change since the last commit",
                k("⇧F7", "Shift+F7"),
                Box::new(crate::editor::PrevChange),
            ),
            act("Here", "Terminal", "Ctrl+`", Box::new(p::ToggleTerminal)),
            act("Here", "Go up a folder", k("⌘↑", "Alt+Up"), Box::new(p::Up)),
            act("Here", "Back", k("⌘[", "Alt+Left"), Box::new(p::Back)),
            act(
                "Here",
                "Forward",
                k("⌘]", "Alt+Right"),
                Box::new(p::Forward),
            ),
            act("Here", "Find duplicates…", "", Box::new(FindDupes)),
            act(
                "Here",
                "Find similar pictures…",
                "",
                Box::new(FindSimilarPictures),
            ),
            act("Here", "What takes space here", "", Box::new(ShowSpace)),
            act("Here", "What changed here", "", Box::new(ShowChanges)),
            act(
                "Here",
                "Compare with the other pane",
                "",
                Box::new(CompareMarks),
            ),
            act("Here", "Sync to the other pane…", "", Box::new(SyncOther)),
            act("Here", "Run script…", "", Box::new(RunScript)),
            act(
                "Here",
                "Import photos from here…",
                "",
                Box::new(ImportPhotos),
            ),
            act("App", "Undo", k("⌘Z", "Ctrl+Z"), Box::new(UndoLast)),
            act("App", "Redo", k("⇧⌘Z", "Ctrl+Shift+Z"), Box::new(RedoLast)),
            act("App", "History", "", Box::new(OpenHistory)),
            act("App", "Backups", "", Box::new(OpenBackups)),
            act("App", "Settings", k("⌘,", "Ctrl+,"), Box::new(OpenSettings)),
            act("App", "Keyboard shortcuts", "?", Box::new(ShowShortcuts)),
            act("App", "Connect over Wi-Fi…", "", Box::new(OpenWifi)),
            act("App", "Nearby computers", "", Box::new(OpenNearby)),
            act("App", "Look for devices again", "", Box::new(LookAgain)),
            act("App", "Connect to a database…", "", Box::new(OpenDatabases)),
            act("App", "New tab", k("⌘T", "Ctrl+T"), Box::new(NewTab)),
            act("App", "Close tab", k("⌘W", "Ctrl+W"), Box::new(CloseTab)),
            act(
                "App",
                "Open a file in this folder by name…",
                k("⌘O", "Ctrl+O"),
                Box::new(QuickOpen),
            ),
            act(
                "App",
                "Reopen closed tab",
                k("⇧⌘T", "Ctrl+Shift+T"),
                Box::new(ReopenTab),
            ),
            act(
                "App",
                "One pane or two",
                k("⌘\\", "Ctrl+\\"),
                Box::new(Split),
            ),
            act(
                "App",
                "Split right",
                k("⌘D", "Ctrl+D"),
                Box::new(SplitRight),
            ),
            act(
                "App",
                "Split down",
                k("⇧⌘D", "Ctrl+Shift+D"),
                Box::new(SplitDown),
            ),
            act("App", "Terminal on the right", "", Box::new(TerminalRight)),
            act("App", "Terminal below", "", Box::new(TerminalBelow)),
            act(
                "App",
                "Maximise pane, or show all",
                k("⇧⌘Return", "Ctrl+Shift+Enter"),
                Box::new(MaximisePane),
            ),
            act("App", "Move pane to a new tab", "", Box::new(PaneToTab)),
            act("App", "Close pane", "", Box::new(ClosePane)),
            act("App", "The other pane", "Tab", Box::new(OtherPane)),
            act(
                "App",
                "File browser",
                k("⌘1", "Ctrl+1"),
                Box::new(ToggleSidebar),
            ),
            act(
                "App",
                "Developer: databases and scripts",
                k("⌘2", "Ctrl+2"),
                Box::new(OpenDeveloper),
            ),
        ];
        // What works on the other pane only when there is one.
        if self.panes.len() < 2 {
            out.retain(|c| c.label != "The other pane");
        }
        let from = self.tab().listing(cx);
        if from.and_then(|p| self.tab().other(&p, cx)).is_none() {
            out.retain(|c| !c.label.contains("the other pane"));
        }
        let here = {
            let p = self.active_pane();
            let p = p.read(cx);
            (p.src.clone(), p.path.clone())
        };
        let mut seen: HashSet<(String, String)> = HashSet::from([here]);
        let mut go =
            |out: &mut Vec<Choice>, group: &'static str, src: &str, path: &str, label: String| {
                if seen.insert((src.to_string(), path.to_string())) {
                    out.push(Choice {
                        group,
                        label,
                        keys: "",
                        cmd: Cmd::Go(src.to_string(), path.to_string()),
                    });
                }
            };
        let name = |path: &str| match basename(path) {
            "" => path.to_string(),
            n => n.to_string(),
        };
        let pc = ferry_core::platform::COMPUTER;
        for f in &self.favs {
            go(
                &mut out,
                "Favourite",
                "pc",
                f,
                format!("{} on {pc}", name(f)),
            );
        }
        for pl in &self.places {
            go(
                &mut out,
                "Place",
                "pc",
                &pl.path,
                format!("{} on {pc}", pl.name),
            );
        }
        for (n, path) in &self.devices.clouds {
            go(&mut out, "Place", "pc", path, format!("{n} on {pc}"));
        }
        for (n, path) in &self.devices.drives {
            go(&mut out, "Disk", "pc", path, n.clone());
        }
        for c in &self.conns {
            go(
                &mut out,
                "Device",
                &c.id,
                "/",
                format!("All of {}", c.label),
            );
            for (q, path) in &c.quick_dirs {
                go(
                    &mut out,
                    "Device",
                    &c.id,
                    path,
                    format!("{q} on {}", c.label),
                );
            }
        }
        for r in &self.recent {
            go(&mut out, "Recent", "pc", r, format!("{} ({r})", name(r)));
        }
        for (i, c) in prefs(cx).db_conns.iter().enumerate() {
            out.push(Choice {
                group: "Database",
                label: format!("Connect to {}", c.title()),
                keys: "",
                cmd: Cmd::Act(Box::new(ConnectDb(i))),
            });
        }
        for (i, w) in self.workspaces.iter().enumerate() {
            out.push(Choice {
                group: "Workspace",
                label: w.name.clone(),
                keys: "",
                cmd: Cmd::Act(Box::new(OpenWorkspace(i))),
            });
        }
        out.push(Choice {
            group: "App",
            label: "Save these tabs as a workspace…".into(),
            keys: "",
            cmd: Cmd::Act(Box::new(SaveWorkspace)),
        });
        for (i, pair) in self.pairs.iter().enumerate() {
            out.push(Choice {
                group: "Sync pair",
                label: format!("{} → {}", name(&pair.from_dir), name(&pair.to_dir)),
                keys: "",
                cmd: Cmd::Act(Box::new(RunPair(i))),
            });
        }
        let open = self.settings.as_ref().map(|(v, _)| v.read(cx));
        for (group, label, d) in crate::settings::palette_commands(cx, open) {
            out.push(Choice {
                group,
                label,
                keys: "",
                cmd: Cmd::Settings(d),
            });
        }
        // After `!`: run on what's selected.
        for s in crate::scripts::found(cx) {
            out.push(Choice {
                group: "Script",
                label: if s.about.is_empty() {
                    s.full_name()
                } else {
                    format!("{}: {}", s.full_name(), s.about)
                },
                keys: "",
                cmd: Cmd::Script(s.path.clone()),
            });
        }
        out
    }

    /// ⇧⌘P: the command palette, over the window.
    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.choices(cx);
        // For the next time: scripts added since are offered after `!`.
        crate::scripts::find_again(cx);
        let v = cx.new(|cx| PaletteView::new(all, window, cx));
        self.show_palette(v, window, cx);
    }

    /// ⌘O: quick open, the palette finding a file in the active pane's folder (and the folders
    /// in it) by name, listed in the background.
    pub(super) fn quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (src, dev, root, hidden, name) = self.active_pane().read(cx).quick_source();
        let from = crate::palette::Source {
            src,
            dev,
            root,
            hidden,
        };
        let hint = format!("A file in {name}, by name");
        let v = cx.new(|cx| PaletteView::quick(hint, from, window, cx));
        self.show_palette(v, window, cx);
    }

    /// A file picked in quick open, looked at again and then opened: it may be gone. On a slow
    /// device the pane may show another folder by then, which it isn't taken from, or another
    /// file may have been picked.
    fn open_picked(
        &mut self,
        src: &str,
        dev: Arc<ferry_core::device::Device>,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let pane = self.files_pane(cx);
        let (was, src) = (pane.read(cx).quick_source(), src.to_string());
        let place = pane.read(cx).label.clone();
        self.picks += 1;
        let pick = self.picks;
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let stat = cx
                .background_executor()
                .spawn(async move { dev.stat(&p) })
                .await;
            if this
                .read_with(cx, |this, _| this.picks != pick)
                .unwrap_or(true)
            {
                return;
            }
            let why = match stat {
                Ok(Some(e)) => {
                    pane.update(cx, |p, cx| {
                        let is = p.quick_source();
                        if (is.0, is.2) == (was.0, was.2) {
                            p.open_found(&src, e, cx);
                        }
                    });
                    return;
                }
                Ok(None) => "it's no longer there.".to_string(),
                Err(e) => e.to_string(),
            };
            let words = format!("Can't open {}: {why}", ferry_core::platform::shown(&path));
            let _ = this.update(cx, |this, cx| {
                let said = crate::pane::Said::new(words, true);
                this.notes.update(cx, |n, cx| n.say(said, place, None, cx));
            });
        })
        .detach();
    }

    fn show_palette(
        &mut self,
        v: Entity<PaletteView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sub = cx.subscribe_in(&v, window, |this, _, ev: &PaletteEvent, window, cx| {
            this.palette = None;
            this.refocus(window, cx);
            match ev {
                PaletteEvent::Close => {}
                PaletteEvent::Run(Cmd::Act(a)) => {
                    let a = a.boxed_clone();
                    // Once the pane has the keyboard, so the action goes to it.
                    window.defer(cx, move |window, cx| window.dispatch_action(a, cx));
                }
                PaletteEvent::Run(Cmd::Go(src, path)) => this
                    .files_pane(cx)
                    .update(cx, |p, cx| p.open_place(src, path.clone(), cx)),
                PaletteEvent::Run(Cmd::Show(path)) => this
                    .files_pane(cx)
                    .update(cx, |p, cx| p.show_file("pc", path.clone(), cx)),
                PaletteEvent::Run(Cmd::Open(src, dev, path)) => {
                    this.open_picked(src, dev.clone(), path.clone(), cx)
                }
                PaletteEvent::Run(Cmd::Script(path)) => {
                    this.open_scripts_in(Some((path.clone(), false)), None, cx)
                }
                PaletteEvent::Run(Cmd::Settings(d)) => {
                    this.open_settings_at(None, window, cx);
                    if let Some((v, _)) = &this.settings {
                        v.update(cx, |s, cx| s.run(*d, window, cx));
                    }
                }
                PaletteEvent::OpenTab {
                    query,
                    found,
                    next,
                    took,
                } => {
                    this.panel = None;
                    this.open_tab(Some(("pc".into(), places::home())), window, cx);
                    let (q, f, n, t) = (query.clone(), found.clone(), *next, *took);
                    this.active_pane()
                        .update(cx, |p, cx| p.show_found(q, f, n, Some(t), cx));
                }
            }
            cx.notify();
        });
        self.palette = Some((v, sub));
        cx.notify();
    }
}
