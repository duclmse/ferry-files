//! Comparing the panes, and syncing one folder into another (and the sync pairs).

use super::tab::Leaf;
use super::*;
use crate::sync::Place as Folder;
use ferry_core::panes::Side;

impl Ferry {
    /// The two panes compared or synced, in reading order: those of a sync, else the one with the
    /// keyboard and its other one.
    pub(super) fn pair_of_panes(&self, cx: &gpui::App) -> Option<(Entity<Pane>, Entity<Pane>)> {
        let panes = self.panes.iter();
        let synced: Vec<_> = panes.filter(|p| p.read(cx).has_sync_bar()).collect();
        if let [a, b] = synced[..] {
            return Some((a.clone(), b.clone()));
        }
        let active = self.tab().listing(cx)?;
        let other = self.tab().other(&active, cx)?;
        let at = |p| self.tab().leaf_of(p);
        Some(match at(&active) < at(&other) {
            true => (active, other),
            false => (other, active),
        })
    }

    /// Marks both panes' items against each other (again, if they were already).
    pub(super) fn compare(&mut self, cx: &mut Context<Self>) {
        let Some((pa, pb)) = self.pair_of_panes(cx) else {
            let pane = self.active_pane();
            pane.update(cx, |p, cx| {
                p.tell(
                    "Open a second pane first (the split button, at the end of the tabs), to compare with it."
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
        // Another pane marked before, with a different one, has marks that say nothing now.
        for p in self.every() {
            if p != pa && p != pb && p.read(cx).comparing() {
                p.update(cx, |p, cx| p.set_marks(None, false, cx));
            }
        }
        let hidden = pa.read(cx).hidden();
        // A sync goes by the files' sizes, so its marks do too.
        let syncing = self.sync.as_ref().map(|(v, _)| v.entity_id());
        let content = self.cmp_content && syncing.is_none();
        self.sync_marking = syncing.is_some();
        cx.spawn(async move |this, cx| {
            let (ad, bd) = (a.1.clone(), b.1.clone());
            let done = cx
                .background_executor()
                .spawn(async move { transfer::mark_dirs(&da, &ad, &db, &bd, hidden, content) })
                .await;
            // Not if the sync it was for was closed, or one was opened since.
            let now = this.update(cx, |this, cx| {
                this.sync_marking = false;
                let on = this.sync.as_ref().map(|(v, _)| v);
                (on.map(|v| v.entity_id()) == syncing)
                    .then(|| on.is_some_and(|v| v.read(cx).diff_only()))
            });
            let Ok(Some(diff_only)) = now else {
                return;
            };
            // Not if either pane went elsewhere meanwhile.
            let here = |p: &Entity<Pane>, at: &(String, String, String), cx: &gpui::AsyncApp| {
                p.read_with(cx, |p, _| p.src == at.0 && p.path == at.1)
            };
            if !here(&pa, &a, cx) || !here(&pb, &b, cx) {
                return;
            }
            match done {
                Ok(m) if syncing.is_some() => {
                    pa.update(cx, |p, cx| p.set_sync_marks(m.a, diff_only, cx));
                    pb.update(cx, |p, cx| p.set_sync_marks(m.b, diff_only, cx));
                }
                Ok(m) => {
                    pa.update(cx, |p, cx| p.set_marks(Some(m.a), content, cx));
                    pb.update(cx, |p, cx| p.set_marks(Some(m.b), content, cx));
                }
                Err(e) => {
                    pa.update(cx, |p, cx| p.tell(e, true, cx));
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
        if self.sync.is_some() {
            self.refresh_sync(cx);
        } else if self.panes.iter().any(|p| p.read(cx).comparing()) {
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
    pub(super) fn sync_to_other(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.tab().listing(cx);
        let Some((from, other)) =
            from.and_then(|p| self.tab().other(&p, cx).map(|other| (p, other)))
        else {
            let pane = self.active_pane();
            pane.update(cx, |p, cx| {
                p.tell(
                    "Open a second pane first (the split button, at the end of the tabs), to sync into it."
                        .into(),
                    true,
                    cx,
                )
            });
            return;
        };
        let from = Self::place_of(&from, cx);
        let to = Self::place_of(&other, cx);
        self.open_sync(from, to, "copy", window, cx);
    }

    /// Opens a saved pair: its folders in the two panes, to sync one into the other.
    pub(super) fn open_pair(&mut self, pair: Pair, window: &mut Window, cx: &mut Context<Self>) {
        match (self.src_for(&pair.from), self.src_for(&pair.to)) {
            (Some((a, al)), Some((b, bl))) => self.open_sync(
                (a, pair.from_dir, al),
                (b, pair.to_dir, bl),
                &pair.mode,
                window,
                cx,
            ),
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

    /// Shows `from` and `to` in the two panes, marked against each other, each with its part of
    /// the sync, which says what syncing would do and does it.
    fn open_sync(
        &mut self,
        from: Folder,
        to: Folder,
        mode: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tell = self.active_pane();
        if let Err(e) = self.can_sync(&from, &to) {
            tell.update(cx, |p, cx| p.tell(e, true, cx));
            return;
        }
        self.stop_sync(cx);
        self.stop_compare(cx);
        self.panel = None;
        self.show_sides(&from, &to, window, cx);
        let v = cx.new(|cx| SyncBar::new(from, to, mode, cx));
        let sub = cx.subscribe_in(&v, window, Self::sync_event);
        self.sync = Some((v, sub));
        self.place_sync_bars(cx);
        self.refresh_sync(cx);
        cx.notify();
    }

    /// Whether `from` can be synced into `to`, or why not.
    fn can_sync(&self, from: &Folder, to: &Folder) -> Result<(), String> {
        self.st.source(Some(&from.0))?;
        let b = self.st.source(Some(&to.0))?;
        if to.0 != "pc" && b.kind() == "everything" {
            return Err(
                "Files on an Everything server can only be read: sync the other way round.".into(),
            );
        }
        transfer::refuse_nested(from.0 == to.0, &from.1, &to.1)
    }

    /// Shows the two folders of a sync side by side, `from` first, with the keyboard in it: in the
    /// tab that shows both, else beside a lone pane that shows one of them, else in a new tab, so
    /// no pane is taken away from its folder. Shown the other way round, they change places.
    fn show_sides(
        &mut self,
        from: &Folder,
        to: &Folder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let find = |tab: usize, at: &Folder, cx: &gpui::App| {
            let mut panes = self.tabs[tab].panes().into_iter();
            panes.find(|p| Self::shows(p, &at.0, &at.1, cx))
        };
        let both = std::iter::once(self.tab_on)
            .chain(0..self.tabs.len())
            .find_map(|i| Some((i, find(i, from, cx)?, find(i, to, cx)?)));
        let new = |this: &mut Self, at: &Folder, side, window: &mut Window, cx: &mut Context<_>| {
            let view = this.active_pane().read(cx).view;
            let pane = this.pane_at(at.0.clone(), at.1.clone(), view, cx);
            this.watch(&pane, cx);
            this.put(Leaf::Files(pane.clone()), side, window, cx);
            pane
        };
        let lone = self.active_pane();
        let one = self.tab().count() == 1;
        let (a, b) = if let Some((tab, a, b)) = both {
            if tab != self.tab_on {
                self.show_tab(tab, window, cx);
            }
            if self.tab().leaf_of(&a) > self.tab().leaf_of(&b) {
                self.tab_mut().swap(&a, &b);
            }
            (a, b)
        } else if one && Self::shows(&lone, &to.0, &to.1, cx) {
            (new(self, from, Side::Left, window, cx), lone)
        } else {
            let a = match one && Self::shows(&lone, &from.0, &from.1, cx) {
                true => lone,
                false => self.open_tab(Some((from.0.clone(), from.1.clone())), window, cx),
            };
            let b = new(self, to, Side::Right, window, cx);
            (a, b)
        };
        // One after the other, so each is the other's other pane.
        self.show_pane(&b, window, cx);
        self.show_pane(&a, window, cx);
    }

    /// Gives the two panes their parts of the sync, once `show_sides` has the folder synced in
    /// the active one. They stay with those tabs.
    fn place_sync_bars(&mut self, cx: &mut Context<Self>) {
        self.clear_sync_bars(cx);
        let Some(bar) = self.sync.as_ref().map(|(v, _)| v.clone()) else {
            return;
        };
        let active = self.active_pane();
        let Some((a, b)) = self.pair_of_panes(cx) else {
            return;
        };
        for p in [a, b] {
            let source = p == active;
            let side = cx.new(|cx| SyncSide::new(bar.clone(), source, cx));
            p.update(cx, |p, cx| p.set_sync_bar(Some(side), cx));
        }
    }

    fn clear_sync_bars(&self, cx: &mut Context<Self>) {
        for p in self.every() {
            p.update(cx, |p, cx| {
                if p.has_sync_bar() {
                    p.set_sync_bar(None, cx)
                }
            });
        }
    }

    /// Ends the sync when one of its two panes was closed.
    pub(super) fn check_sync(&mut self, cx: &mut Context<Self>) {
        let left = self
            .every()
            .into_iter()
            .filter(|p| p.read(cx).has_sync_bar());
        if self.sync.is_some() && left.count() < 2 {
            self.stop_sync(cx);
        }
    }

    /// Whether both panes show the folders of the sync there is.
    fn sync_shown(&self, cx: &gpui::App) -> bool {
        let (Some((v, _)), Some((a, b))) = (&self.sync, self.pair_of_panes(cx)) else {
            return false;
        };
        let (from, to) = v.read(cx).places();
        let both =
            |a: &_, b: &_| Self::shows(a, &from.0, &from.1, cx) && Self::shows(b, &to.0, &to.1, cx);
        both(&a, &b) || both(&b, &a)
    }

    /// Marks the two folders of a sync again when they're both shown without marks.
    pub(super) fn mark_sync(&mut self, cx: &mut Context<Self>) {
        // Until the sync has its own comparison, which marks them as it comes.
        let known = self
            .sync
            .as_ref()
            .is_some_and(|(v, _)| v.read(cx).compared());
        if known
            && !self.sync_marking
            && self.sync_shown(cx)
            && self
                .pair_of_panes(cx)
                .is_some_and(|(a, b)| !a.read(cx).comparing() || !b.read(cx).comparing())
        {
            self.compare(cx);
        }
    }

    /// Ends the sync: the panes' parts of it and the marks go. One that's running goes on.
    pub(super) fn stop_sync(&mut self, cx: &mut Context<Self>) {
        if self.sync.take().is_some() {
            self.clear_sync_bars(cx);
            self.stop_compare(cx);
            cx.notify();
        }
    }

    /// Compares the sync's two folders again: what it would do, and their marks.
    pub(super) fn refresh_sync(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.sync.as_ref().map(|(v, _)| v.clone()) else {
            return;
        };
        // While it runs, what's left to do changes all the time: it's compared once it ends.
        if v.read(cx).busy() {
            return;
        }
        let tell = self.active_pane();
        let (from, to) = v.read(cx).places();
        let devs = (self.st.source(Some(&from.0)), self.st.source(Some(&to.0)));
        let (a, b) = match devs {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                self.stop_sync(cx);
                tell.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let hidden = tell.read(cx).hidden();
        let asked = v.update(cx, |v, cx| v.comparing(cx));
        cx.spawn(async move |this, cx| {
            let (fd, td) = (from.1, to.1);
            let done = cx
                .background_executor()
                .spawn(async move { transfer::compare_report(&a, &fd, &b, &td, hidden) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Not if it was closed, or asked again, meanwhile.
                let here = this.sync.as_ref().is_some_and(|(x, _)| *x == v);
                if !here || !v.read(cx).waits_for(asked) {
                    return;
                }
                match done {
                    Err(e) => {
                        this.stop_sync(cx);
                        tell.update(cx, |p, cx| p.tell(e, true, cx));
                    }
                    Ok(report) => {
                        v.update(cx, |v, cx| v.set_report(report, hidden, cx));
                        if this.sync_shown(cx) {
                            this.compare(cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// What was pressed in the panes' parts of the sync.
    fn sync_event(
        &mut self,
        v: &Entity<SyncBar>,
        ev: &SyncEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (from, to) = v.read(cx).places();
        match ev {
            SyncEvent::Close => self.stop_sync(cx),
            SyncEvent::Again => {
                self.show_sides(&from, &to, window, cx);
                self.place_sync_bars(cx);
                self.refresh_sync(cx);
            }
            SyncEvent::Swap { mode } => {
                let diff_only = v.read(cx).diff_only();
                self.open_sync(to, from, mode, window, cx);
                // Kept as it was, if it could be swapped.
                if let Some((v, _)) = &self.sync {
                    v.update(cx, |v, cx| v.set_diff_only(diff_only, cx));
                }
            }
            SyncEvent::DiffOnly(on) => {
                if self.sync_shown(cx)
                    && let Some((a, b)) = self.pair_of_panes(cx)
                {
                    for p in [a, b] {
                        p.update(cx, |p, cx| p.set_diff_only(*on, cx));
                    }
                }
            }
            SyncEvent::Save { mode } => {
                self.pairs_by_serial(&from, &to);
                let pair = Pair {
                    from: self.place_key(&from.0),
                    from_dir: from.1,
                    to: self.place_key(&to.0),
                    to_dir: to.1,
                    mode: mode.to_string(),
                };
                self.pairs.retain(|x| {
                    !(x.from == pair.from
                        && x.from_dir == pair.from_dir
                        && x.to == pair.to
                        && x.to_dir == pair.to_dir)
                });
                self.pairs.push(pair);
                self.remember(cx);
                self.unfold_side("pairs", cx);
                if !self.sidebar_in_view(cx) {
                    self.active_pane().update(cx, |p, cx| {
                        p.tell("Saved under Sync pairs in the sidebar.".into(), false, cx)
                    });
                }
                cx.notify();
            }
            SyncEvent::Run {
                mode,
                remove,
                hidden,
            } => {
                self.pairs_by_serial(&from, &to);
                self.remember(cx);
                self.sync(v, mode, remove.clone(), *hidden, cx);
            }
        }
    }

    /// Runs a sync as a transfer, telling the active pane how it went.
    fn sync(
        &mut self,
        bar: &Entity<SyncBar>,
        mode: &'static str,
        remove: Vec<String>,
        hidden: bool,
        cx: &mut Context<Self>,
    ) {
        let (from, to) = bar.read(cx).places();
        let bar = bar.downgrade();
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
            doing: format!("Syncing into {}", super::place_words(&to.0, &to.2, &to.1)),
            to: Some(super::place_of(&to.0, &to.2, &to.1)),
            waits: transfers::LOOKING,
            progress: progress.clone(),
            stop: stop.clone(),
            rate: Default::default(),
            again: None,
        });
        let opts = Opts {
            verify: prefs(cx).verify,
            stream: prefs(cx).stream_copies,
            direct: prefs(cx).direct_copies,
            at_once: None,
            ..Opts::default()
        };
        let _ = bar.update(cx, |b, cx| b.set_busy(true, cx));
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
                            ferry_core::platform::shown_on(&to.0, &to.1),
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
                let named = Named::new(&to.0, &to.1);
                tell.update(cx, |p, cx| p.tell_of(words, error, named, cx));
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
                let _ = bar.update(cx, |b, cx| b.set_busy(false, cx));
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
