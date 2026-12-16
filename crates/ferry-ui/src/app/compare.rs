//! Comparing the panes, and syncing one folder into another (and the sync pairs).

use super::*;

impl Ferry {
    /// The first two panes, when there are two.
    pub(super) fn pair_of_panes(&self) -> Option<(Entity<Pane>, Entity<Pane>)> {
        match self.panes.as_slice() {
            [a, b, ..] => Some((a.clone(), b.clone())),
            _ => None,
        }
    }

    /// Marks both panes' items against each other (again, if they were already).
    pub(super) fn compare(&mut self, cx: &mut Context<Self>) {
        let Some((pa, pb)) = self.pair_of_panes() else {
            let pane = self.active_pane();
            pane.update(cx, |p, cx| {
                p.tell(
                    "Open a second pane first (the split button, top left), to compare with it."
                        .into(),
                    true,
                    cx,
                )
            });
            return;
        };
        let (a, b) = (Self::place_of(&pa, cx), Self::place_of(&pb, cx));
        let devs = (self.st.source(Some(&a.0)), self.st.source(Some(&b.0)));
        let (da, db) = match devs {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => {
                pa.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        if let Err(e) = transfer::refuse_nested(a.0 == b.0, &a.1, &b.1) {
            self.active_pane().update(cx, |p, cx| p.tell(e, true, cx));
            return;
        }
        let hidden = pa.read(cx).hidden();
        let content = self.cmp_content;
        cx.spawn(async move |_, cx| {
            let (ad, bd) = (a.1.clone(), b.1.clone());
            let done = cx
                .background_executor()
                .spawn(async move { transfer::mark_dirs(&da, &ad, &db, &bd, hidden, content) })
                .await;
            // Not if either pane went elsewhere meanwhile.
            let here = |p: &Entity<Pane>, at: &(String, String, String), cx: &gpui::AsyncApp| {
                p.read_with(cx, |p, _| p.src == at.0 && p.path == at.1)
                    .unwrap_or(false)
            };
            if !here(&pa, &a, cx) || !here(&pb, &b, cx) {
                return;
            }
            match done {
                Ok(m) => {
                    let _ = pa.update(cx, |p, cx| p.set_marks(Some(m.a), content, cx));
                    let _ = pb.update(cx, |p, cx| p.set_marks(Some(m.b), content, cx));
                }
                Err(e) => {
                    let _ = pa.update(cx, |p, cx| p.tell(e, true, cx));
                }
            }
        })
        .detach();
    }

    pub(super) fn stop_compare(&mut self, cx: &mut Context<Self>) {
        for p in self.every() {
            p.update(cx, |p, cx| {
                if p.comparing() {
                    p.set_marks(None, false, cx)
                }
            });
        }
    }

    /// Compares again when the panes are being compared: after files went across.
    pub(super) fn recompare(&mut self, cx: &mut Context<Self>) {
        if self.panes.iter().any(|p| p.read(cx).comparing()) {
            self.compare(cx);
        }
    }

    /// A device as a sync pair keeps it: "pc", or its kind and serial number.
    pub(super) fn place_key(&self, src: &str) -> String {
        if src == "pc" {
            return "pc".into();
        }
        self.st
            .source(Some(src))
            .map(|d| d.key())
            .unwrap_or_default()
    }

    /// The connected device a sync pair names, by its id. One kept by name (before devices were
    /// kept by serial number) is found by that, unless two connected devices have it: it isn't
    /// guessed which to sync with.
    pub(super) fn src_for(&self, key: &str) -> Option<(String, String)> {
        if key == "pc" {
            return Some(("pc".into(), self.st.pc.label()));
        }
        let devs = self.st.devs();
        let one = devs.iter().find(|(_, c)| c.dev.key() == key).or_else(|| {
            let mut named = devs.iter().filter(|(_, c)| c.dev.place() == key);
            named.next().filter(|_| named.next().is_none())
        });
        one.map(|(id, c)| (id.clone(), c.dev.label()))
    }

    /// Sync pairs kept by a device's name, from before devices were kept by serial number, are kept
    /// by its serial number once one is run between `from` and `to`: those are the devices it's for.
    fn pairs_by_serial(&mut self, from: &(String, String, String), to: &(String, String, String)) {
        let names = |src: &str| {
            let dev = self.st.source(Some(src)).ok()?;
            Some((dev.place(), dev.key()))
        };
        if let (Some(f), Some(t)) = (names(&from.0), names(&to.0)) {
            for p in &mut self.pairs {
                p.by_serial((&f.0, &f.1, &from.1), (&t.0, &t.1, &to.1));
            }
        }
    }

    /// Sync the active pane's folder into the other pane's.
    pub(super) fn sync_to_other(&mut self, cx: &mut Context<Self>) {
        let Some(other) = self
            .panes
            .iter()
            .enumerate()
            .find(|(j, _)| *j != self.active)
            .map(|(_, p)| p.clone())
        else {
            let pane = self.active_pane();
            pane.update(cx, |p, cx| {
                p.tell(
                    "Open a second pane first (the split button, top left), to sync into it."
                        .into(),
                    true,
                    cx,
                )
            });
            return;
        };
        let from = Self::place_of(&self.active_pane(), cx);
        let to = Self::place_of(&other, cx);
        self.preview_sync(from, to, "copy", cx);
    }

    /// Runs a saved pair's preview.
    pub(super) fn open_pair(&mut self, pair: Pair, cx: &mut Context<Self>) {
        match (self.src_for(&pair.from), self.src_for(&pair.to)) {
            (Some((a, al)), Some((b, bl))) => {
                self.preview_sync((a, pair.from_dir, al), (b, pair.to_dir, bl), &pair.mode, cx)
            }
            _ => {
                let pane = self.active_pane();
                pane.update(cx, |p, cx| {
                    p.tell(
                        "Connect both devices of this sync pair first.".into(),
                        true,
                        cx,
                    )
                });
            }
        }
    }

    /// Compares `from` with `to` and shows what syncing would do, to confirm.
    pub(super) fn preview_sync(
        &mut self,
        from: (String, String, String),
        to: (String, String, String),
        mode: &str,
        cx: &mut Context<Self>,
    ) {
        let tell = self.active_pane();
        let devs = (self.st.source(Some(&from.0)), self.st.source(Some(&to.0)));
        let (a, b) = match devs {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                tell.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        if to.0 != "pc" && b.kind() == "everything" {
            tell.update(cx, |p, cx| {
                p.tell(
                    "Files on an Everything server can only be read: sync the other way round."
                        .into(),
                    true,
                    cx,
                )
            });
            return;
        }
        if let Err(e) = transfer::refuse_nested(from.0 == to.0, &from.1, &to.1) {
            tell.update(cx, |p, cx| p.tell(e, true, cx));
            return;
        }
        tell.update(cx, |p, cx| {
            p.tell("Comparing the two folders…".into(), false, cx)
        });
        let hidden = tell.read(cx).hidden();
        let mode = mode.to_string();
        cx.spawn(async move |this, cx| {
            let (fd, td) = (from.1.clone(), to.1.clone());
            let done = cx
                .background_executor()
                .spawn(async move { transfer::compare_report(&a, &fd, &b, &td, hidden) })
                .await;
            let _ = this.update(cx, |this, cx| match done {
                Err(e) => tell.update(cx, |p, cx| p.tell(e, true, cx)),
                Ok(report) => {
                    tell.update(cx, |p, cx| p.tell(String::new(), false, cx));
                    let v = cx.new(|cx| SyncView::new(from, to, report, &mode, cx));
                    let sub = cx.subscribe(&v, |this, _, ev: &SyncEvent, cx| match ev {
                        SyncEvent::Close => {
                            this.panel = None;
                            cx.notify();
                        }
                        SyncEvent::Save { from, to, mode } => {
                            this.pairs_by_serial(from, to);
                            let pair = Pair {
                                from: this.place_key(&from.0),
                                from_dir: from.1.clone(),
                                to: this.place_key(&to.0),
                                to_dir: to.1.clone(),
                                mode: mode.to_string(),
                            };
                            this.pairs.retain(|x| {
                                !(x.from == pair.from
                                    && x.from_dir == pair.from_dir
                                    && x.to == pair.to
                                    && x.to_dir == pair.to_dir)
                            });
                            this.pairs.push(pair);
                            this.remember(cx);
                            let pane = this.active_pane();
                            pane.update(cx, |p, cx| {
                                p.tell("Saved under Sync pairs in the sidebar.".into(), false, cx)
                            });
                            cx.notify();
                        }
                        SyncEvent::Run {
                            from,
                            to,
                            mode,
                            remove,
                        } => {
                            this.panel = None;
                            this.pairs_by_serial(from, to);
                            this.remember(cx);
                            this.sync(from.clone(), to.clone(), mode, remove.clone(), cx);
                        }
                    });
                    this.show_panel(v.into(), sub, cx);
                }
            });
        })
        .detach();
    }

    /// Runs a sync as a transfer, telling the active pane how it went.
    pub(super) fn sync(
        &mut self,
        from: (String, String, String),
        to: (String, String, String),
        mode: &'static str,
        remove: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let tell = self.active_pane();
        let devs = (self.st.source(Some(&from.0)), self.st.source(Some(&to.0)));
        let (a, b) = match devs {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                tell.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let id = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        self.jobs.push(Job {
            id,
            doing: format!("Syncing into {}", crate::pane::folder_name(&to.2, &to.1)),
            progress: progress.clone(),
            stop: stop.clone(),
            rate: Default::default(),
            again: None,
        });
        let opts = Opts {
            verify: prefs(cx).verify,
            ..Opts::default()
        };
        let hidden = tell.read(cx).hidden();
        cx.notify();
        let ticking = self.jobs.len() == 1;
        cx.spawn(async move |this, cx| {
            let (f, t) = (from.1.clone(), to.1.clone());
            let done = cx
                .background_executor()
                .spawn(async move {
                    transfer::run_sync(
                        &a,
                        &b,
                        &f,
                        &t,
                        hidden,
                        crate::sync::mode_of(mode),
                        &remove,
                        id,
                        opts,
                        &stop,
                        |p| {
                            if let Ok(mut slot) = progress.lock() {
                                *slot = Some(p);
                            }
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.jobs.retain(|j| j.id != id);
                let (words, error) = match &done {
                    Err(e) => (e.clone(), true),
                    Ok(r) => {
                        let mut w = format!(
                            "{}Synced {} into {}: copied {}",
                            if r.cancelled { "Stopped. " } else { "" },
                            basename(&from.1),
                            to.1,
                            r.copied
                        );
                        if r.removed > 0 {
                            w += &format!(", removed {}", r.removed);
                        }
                        w += ".";
                        if !r.backups.is_empty() || r.removed > 0 {
                            w += &format!(
                                " What was replaced or removed is in Backups on {}.",
                                ferry_core::platform::COMPUTER
                            );
                        }
                        if !r.skipped.is_empty() {
                            w += &format!(" {} skipped.", r.skipped.len());
                        }
                        (w, !r.skipped.is_empty())
                    }
                };
                tell.update(cx, |p, cx| p.tell(words, error, cx));
                for p in &this.every() {
                    p.update(cx, |p, cx| {
                        let root = to.1.trim_end_matches('/');
                        if p.src == to.0
                            && (p.path == to.1 || p.path.starts_with(&format!("{root}/")))
                        {
                            p.load(cx);
                        }
                    });
                }
                this.recompare(cx);
                cx.notify();
            });
        })
        .detach();
        if ticking {
            Self::tick(cx);
        }
    }
}
