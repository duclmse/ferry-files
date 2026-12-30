//! Copies, moves and imports, run in the background with their progress and Stop.

use super::notes::{Notes, naming, row, stacked};
use super::*;
use std::time::Instant;

/// What a copy says until it knows how much there is.
pub(super) const LOOKING: &str = "Looking at what to copy…";

impl Ferry {
    /// Copies (or moves) `paths` on `src` into the folder `to` shows, in the background, with
    /// progress under the panes and a Stop button (`ferry_core::transfer::run_transfer`).
    pub(super) fn transfer(
        &mut self,
        src: String,
        paths: Vec<String>,
        to: Entity<Pane>,
        moving: bool,
        cx: &mut Context<Self>,
    ) {
        self.transfer_with(src, paths, to, None, moving, false, cx)
    }

    /// A copy or move; with `replace`, files already there are written over (backed up first).
    /// Otherwise, files whose names are taken where they go are asked about first (`ask::clash`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn transfer_with(
        &mut self,
        src: String,
        paths: Vec<String>,
        to: Entity<Pane>,
        into: Option<(String, String)>,
        moving: bool,
        replace: bool,
        cx: &mut Context<Self>,
    ) {
        let go = Go {
            src,
            paths,
            into,
            moving,
            replace,
            resume: false,
            choices: None,
            then_remove: None,
        };
        self.transfer_go(go, to, cx)
    }

    /// Runs a copy that stopped or failed again (Retry, Resume), told about in the pane `to`:
    /// what it did already counts as done, and the names taken go as was chosen then.
    pub(super) fn run_again(
        &mut self,
        a: crate::pane::Again,
        to: Entity<Pane>,
        cx: &mut Context<Self>,
    ) {
        let go = Go {
            src: a.src,
            paths: a.paths,
            into: Some(a.to),
            moving: a.moving,
            replace: a.replace,
            resume: true,
            choices: Some(a.choices),
            then_remove: None,
        };
        self.transfer_go(go, to, cx)
    }

    /// Moves what's in folder `from` into folder `into` on the pane's device, then removes `from`
    /// once it's empty: a folder renamed to the name of one beside it, combined with it.
    pub(super) fn combine(
        &mut self,
        from: String,
        into: String,
        paths: Vec<String>,
        to: Entity<Pane>,
        cx: &mut Context<Self>,
    ) {
        let src = to.read(cx).src.clone();
        let go = Go {
            src: src.clone(),
            paths,
            into: Some((src, into)),
            moving: true,
            replace: false,
            resume: false,
            choices: None,
            then_remove: Some(from),
        };
        self.transfer_go(go, to, cx)
    }

    fn transfer_go(&mut self, go: Go, to: Entity<Pane>, cx: &mut Context<Self>) {
        let Go {
            src,
            paths,
            into,
            moving,
            replace,
            resume,
            choices,
            then_remove,
        } = go;
        let (to_src, to_dir, to_label) = {
            let t = to.read(cx);
            match into {
                // Into a folder on another device (dropped on the sidebar): its name.
                Some((s, d)) if s != t.src => {
                    let label = self
                        .conns
                        .iter()
                        .find(|c| c.id == s)
                        .map_or(ferry_core::platform::COMPUTER.to_string(), |c| {
                            c.label.clone()
                        });
                    (s, d, label)
                }
                Some((_, d)) => (t.src.clone(), d, t.label.clone()),
                None => (t.src.clone(), t.path.clone(), t.label.clone()),
            }
        };
        if ferry_core::inside::fixed(&to_dir).is_some() {
            to.update(cx, |p, cx| {
                p.tell(ferry_core::inside::not_into(&to_dir).into(), true, cx)
            });
            return;
        }
        // An archive that's only read keeps its files: moved out, they're copied.
        let moving = moving && !paths.iter().any(|p| ferry_core::inside::fixed(p).is_some());
        let devs = (self.st.source(Some(&src)), self.st.source(Some(&to_src)));
        let (a, b) = match devs {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                to.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let same = src == to_src;
        if same && !paths.is_empty() && paths.iter().all(|p| dirname(p) == to_dir) {
            to.update(cx, |p, cx| {
                p.tell("They're already in this folder.".into(), true, cx)
            });
            return;
        }
        if choices.is_none() || resume {
            let mut changed = vec![(b.clone(), to_dir.clone())];
            if moving {
                changed.extend(paths.iter().map(|p| (a.clone(), p.clone())));
            }
            let me = cx.entity().downgrade();
            let again = Go {
                src: src.clone(),
                paths: paths.clone(),
                into: Some((to_src.clone(), to_dir.clone())),
                moving,
                replace,
                resume,
                choices: choices.clone(),
                then_remove: then_remove.clone(),
            };
            let pane = to.clone();
            let go = move |cx: &mut gpui::App| {
                let _ = me.update(cx, |this, cx| this.transfer_go(again, pane, cx));
            };
            if crate::ask::signed::first(&changed, cx, go) {
                // Counted as started, as below.
                self.next_job += 1;
                return;
            }
        }
        // Names taken where they go: asked about first, then it starts again with the answers.
        let Some(choices) = choices.or(replace.then(Default::default)) else {
            // Counted as started (a cut is used up), whatever's answered.
            self.next_job += 1;
            let me = cx.entity().downgrade();
            let (a2, b2, paths2, to_dir2) = (a.clone(), b.clone(), paths.clone(), to_dir.clone());
            let checked = cx.background_executor().spawn(async move {
                let stop = AtomicBool::new(false);
                let found =
                    transfer::clashes(&a2, &b2, same, &paths2, &to_dir2, &stop).unwrap_or_default();
                // A `conflict` rule names some of them; the rest are asked about.
                let mut named = transfer::Choices::new();
                let mut asked = vec![];
                for c in found {
                    let dir = dirname(&c.there.path);
                    match ferry_core::scripts::rules::rename_for(
                        &b2,
                        &dir,
                        &c.there.name,
                        &c.from.path,
                    ) {
                        Some(n) => {
                            named.insert(c.from.path.clone(), transfer::Choice::Named(n));
                        }
                        None => asked.push(c),
                    }
                }
                (asked, named)
            });
            let go = Go {
                src,
                paths,
                into: Some((to_src, to_dir.clone())),
                moving,
                replace,
                resume,
                choices: None,
                then_remove,
            };
            cx.spawn(async move |_, cx| {
                let (found, named) = checked.await;
                cx.update(|cx| {
                    if found.is_empty() {
                        let _ = me.update(cx, |this, cx| {
                            this.transfer_go(
                                Go {
                                    choices: Some(named),
                                    ..go
                                },
                                to,
                                cx,
                            )
                        });
                        return;
                    }
                    let n = found.len();
                    let title = format!(
                        "{} already {} in {}",
                        if n == 1 {
                            format!("“{}”", found[0].from.name)
                        } else {
                            format!("{n} files with these names")
                        },
                        if n == 1 { "is" } else { "are" },
                        basename(&to_dir)
                    );
                    let verb = if go.moving { "Move" } else { "Copy" };
                    let go = std::cell::RefCell::new(Some(go));
                    crate::ask::clash::ask(
                        title,
                        verb,
                        found,
                        move |mut choices, _, cx| {
                            let Some(go) = go.borrow_mut().take() else {
                                return;
                            };
                            choices.extend(named.clone());
                            let to = to.clone();
                            let _ = me.update(cx, |this, cx| {
                                this.transfer_go(
                                    Go {
                                        choices: Some(choices),
                                        ..go
                                    },
                                    to,
                                    cx,
                                )
                            });
                        },
                        cx,
                    );
                })
            })
            .detach();
            return;
        };
        let place = place_words(&to_src, &to_label, &to_dir);
        let id = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        self.jobs.push(Job {
            id,
            doing: format!("{} to {place}", if moving { "Moving" } else { "Copying" }),
            to: Some(place_of(&to_src, &to_label, &to_dir)),
            waits: LOOKING,
            progress: progress.clone(),
            stop: stop.clone(),
            rate: Default::default(),
            again: Some(crate::pane::Again {
                src: src.clone(),
                paths: paths.clone(),
                to: (to_src.clone(), to_dir.clone()),
                moving,
                replace,
                choices: choices.clone(),
            }),
        });
        self.remember(cx);
        let from_dirs: Vec<String> = paths.iter().map(|p| dirname(p)).collect();
        let (again_paths, chosen) = (paths.clone(), choices.clone());
        let opts = Opts {
            moving,
            replace,
            resume,
            verify: prefs(cx).verify,
            stream: prefs(cx).stream_copies,
            direct: prefs(cx).direct_copies,
            at_once: None,
        };
        // Videos playing what's moved let go first, and play on where it went.
        let mut held = false;
        if moving {
            for p in &paths {
                held |= crate::player::let_go_of(&a, p, cx);
            }
        }
        let followed = (a.clone(), b.clone(), paths.clone());
        cx.notify();
        let ticking = self.jobs.len() == 1;
        cx.spawn(async move |this, cx| {
            let to_dir2 = to_dir.clone();
            let done = cx
                .background_executor()
                .spawn(async move {
                    crate::player::settle(held);
                    let told = |p| {
                        if let Ok(mut slot) = progress.lock() {
                            *slot = Some(p);
                        }
                    };
                    match &then_remove {
                        // Folders combined: the one renamed goes once all it held has moved.
                        Some(dir) => transfer::run_combine(
                            &a, id, dir, &to_dir2, opts, &choices, &stop, told,
                        ),
                        None => transfer::run_transfer_choosing(
                            &a, &b, same, id, &paths, &to_dir2, opts, &choices, &stop, told,
                        ),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if held {
                    let (a, b, moved) = &followed;
                    let made: &[String] = done.as_ref().map_or(&[], |r| &r.made);
                    for p in moved {
                        let new = ferry_core::device::join(&to_dir, basename(p));
                        if made.contains(&new) {
                            crate::player::follow_moved(a, p, (&to_src, b), &new, cx);
                        }
                        // Not moved (or moved into a folder already there): where it was.
                        crate::player::follow(a, p, p, cx);
                    }
                }
                this.jobs.retain(|j| j.id != id);
                // Finished, stopped or failed: no longer kept for the next launch.
                this.remember(cx);
                let (words, failed) = report_words(&done, moving, &place);
                if failed && !done.as_ref().is_ok_and(|r| r.cancelled) {
                    let from = followed.2.clone();
                    crate::rules::failed(followed.0.clone(), to_dir.clone(), from, words, cx);
                }
                if let Ok(r) = &done {
                    if let Ok(dev) = this.st.source(Some(&to_src)) {
                        crate::rules::copied(dev, to_dir.clone(), r.made.clone(), cx);
                    }
                    let what = report_words(&done, moving, &place).0;
                    let n = from_dirs.len();
                    if !r.zips.is_empty() {
                        if let Some(u) = Undo::of_zips(r, &src, &to_src, &to_dir, n) {
                            this.did(what, u);
                        }
                    } else if !moving && !r.made.is_empty() {
                        this.did(
                            what,
                            Undo::Copy {
                                to: to_src.clone(),
                                made: r.made.clone(),
                            },
                        );
                    } else if moving
                        && !r.cancelled
                        && r.skipped.is_empty()
                        && r.already == 0
                        && r.made.len() == from_dirs.len()
                    {
                        // Back only when it went whole into new places: otherwise moving back
                        // would take files that were there before too.
                        let back = r.made.iter().cloned().zip(from_dirs.clone()).collect();
                        let u = Undo::Move {
                            from: src.clone(),
                            to: to_src.clone(),
                            back,
                        };
                        this.favs_follow(&u, false, cx);
                        this.did(what, u);
                    }
                }
                let (words, error) = report_words(&done, moving, &place);
                // Stopped or failed: Retry runs it again, counting what's already there as done.
                let again = match &done {
                    Err(_) => true,
                    Ok(r) => r.cancelled,
                }
                .then(|| crate::pane::Again {
                    src: src.clone(),
                    paths: again_paths,
                    to: (to_src.clone(), to_dir.clone()),
                    moving,
                    replace,
                    choices: chosen,
                });
                let named = place_of(&to_src, &to_label, &to_dir);
                to.update(cx, |p, cx| {
                    p.tell_again(words, error, again, Some(named), cx)
                });
                // The folders ZIPs changed are in: the ZIPs' sizes and dates there.
                let zips: Vec<(String, String)> = done
                    .iter()
                    .flat_map(|r| &r.zips)
                    .map(|(at_to, z)| {
                        let on = if *at_to { &to_src } else { &src };
                        (on.clone(), dirname(&z.archive))
                    })
                    .collect();
                // Both ends changed: the panes that show them list them again.
                for p in &this.every() {
                    p.update(cx, |p, cx| {
                        let mut dirs: Vec<&str> = vec![];
                        if p.src == to_src {
                            dirs.push(&to_dir);
                        }
                        if moving && p.src == src {
                            dirs.extend(from_dirs.iter().map(String::as_str));
                        }
                        dirs.extend(zips.iter().filter(|z| z.0 == p.src).map(|z| &*z.1));
                        p.relist_if_shown(&dirs, cx);
                    });
                }
                // And the sidebar's folders open there, listed again.
                let mut open: Vec<(String, String)> = vec![(to_src.clone(), to_dir.clone())];
                if moving {
                    open.extend(from_dirs.iter().map(|d| (src.clone(), d.clone())));
                }
                for (s, d) in open {
                    if this.side_open.contains_key(&(s.clone(), d.clone())) {
                        this.side_list(s, d, cx);
                    }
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

    /// What to keep for the next launch: the copies offered to resume and those running, where
    /// both ends are the computer (a phone's or server's id is new at each connection).
    pub(super) fn unfinished(&self) -> Vec<crate::pane::Again> {
        let mut v: Vec<crate::pane::Again> = vec![];
        for a in self
            .paused
            .iter()
            .chain(self.jobs.iter().filter_map(|j| j.again.as_ref()))
        {
            if a.src == "pc" && a.to.0 == "pc" && !v.contains(a) {
                v.push(a.clone());
            }
        }
        v
    }

    /// The copies not finished when Ferry quit, each with Resume and Dismiss.
    pub(super) fn paused_rows(&self, cx: &mut Context<Self>) -> Vec<impl IntoElement> {
        let t = theme(cx);
        self.paused
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let n = a.paths.len();
                let what = if n == 1 {
                    format!("“{}”", basename(&a.paths[0]))
                } else {
                    format!("{n} items")
                };
                let to = place_of(&a.to.0, ferry_core::platform::COMPUTER, &a.to.1);
                let words = format!(
                    "{} {what} to {} wasn't finished when Ferry quit.",
                    if a.moving { "Moving" } else { "Copying" },
                    to.words
                );
                row(t)
                    .id(("paused", i))
                    .role(gpui::Role::Status)
                    .aria_label(words.clone())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(naming(
                        ("paused-words", i),
                        words,
                        Some(&to),
                        t,
                        Self::going(cx),
                    )))
                    .child(
                        stacked()
                            .child(icon_button(
                                ("resume", i),
                                Icon::Play,
                                "Resume: files already copied are counted as done",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| this.resume(i, cx)),
                            ))
                            .child(icon_button(
                                ("forget", i),
                                Icon::Close,
                                "Dismiss: leave it as it is",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| {
                                    if i < this.paused.len() {
                                        this.paused.remove(i);
                                        this.remember(cx);
                                        cx.notify();
                                    }
                                }),
                            )),
                    )
            })
            .collect()
    }

    /// Goes to the folder a row of work going on names, as it's clicked.
    fn going(cx: &mut Context<Self>) -> impl Fn(&Named, &mut Window, &mut App) + 'static {
        let me = cx.entity().downgrade();
        move |to, window, cx| {
            let _ = me.update(cx, |this, cx| {
                this.go(to.src.clone(), to.dir.clone(), window, cx)
            });
        }
    }

    /// Runs paused copy `i` again, told about in the active pane.
    fn resume(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.paused.len() {
            return;
        }
        let a = self.paused.remove(i);
        let pane = self.active_pane();
        self.run_again(a, pane, cx);
        self.remember(cx);
        cx.notify();
    }

    /// Shows the progress while any transfer runs.
    pub(super) fn tick(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let more = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        !this.jobs.is_empty()
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    /// Pane `pane` changed: what it said goes in the notifications, and they're drawn again when
    /// the work it has going on changed. Shown or not, a pane tells this.
    pub(super) fn notice_changed(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        if let Some(said) = pane.update(cx, |p, _| p.take_said()) {
            let place = pane.read(cx).label.clone();
            let from = pane.downgrade();
            self.notes
                .update(cx, |n, cx| n.say(said, place, Some(from), cx));
        }
        let id = pane.entity_id();
        let key = pane.read(cx).doing_now();
        if self.doing_seen.get(&id) != key.as_ref() {
            match key {
                Some(k) => self.doing_seen.insert(id, k),
                None => self.doing_seen.remove(&id),
            };
            cx.notify();
        }
    }

    /// The notifications, with a row for each work going on: the copies left unfinished at the
    /// last quit, each transfer running, and each tab's work (a tab not shown's too, so it isn't
    /// lost from view).
    pub(super) fn notifications(&mut self, cx: &mut Context<Self>) -> Entity<Notes> {
        let mut rows: Vec<gpui::AnyElement> = self
            .paused_rows(cx)
            .into_iter()
            .map(|r| r.into_any_element())
            .collect();
        rows.extend(self.offer_row(cx));
        rows.extend(self.progress(cx));
        rows.extend(self.web_rows(cx));
        #[cfg(feature = "fsd")]
        rows.extend(self.code_rows(cx));
        let tabs: Vec<Entity<Pane>> = self.tabs.iter().flatten().cloned().collect();
        for (k, tab) in tabs.into_iter().enumerate() {
            if let Some(doing) = tab.read(cx).doing_line(theme(cx)) {
                // Each in its own id, as the panes' buttons are named alike.
                rows.push(div().id(("doing", k)).child(doing).into_any_element());
            }
        }
        self.notes.update(cx, |n, _| n.set_live(rows));
        self.notes.clone()
    }

    /// A row for each transfer running: what it does, how far it is, its speed and the time
    /// left, and Stop.
    pub(super) fn progress(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme(cx);
        self.jobs
            .iter()
            .map(|job| {
                let p = job.progress.lock().ok().and_then(|p| p.clone());
                let (words, frac, pace) = match &p {
                    Some(p) if p.files_total > 0 => {
                        let frac = if p.bytes_total > 0 {
                            p.bytes_done as f64 / p.bytes_total as f64
                        } else {
                            p.files_done as f64 / p.files_total as f64
                        };
                        let speed = job.rate.borrow_mut().add(Instant::now(), p.bytes_done);
                        let pace = speed.map(|s| {
                            let left = p.bytes_total.saturating_sub(p.bytes_done);
                            pace_words(s, left)
                        });
                        (
                            format!(
                                "{} of {} files, {:.0}%",
                                p.files_done,
                                p.files_total,
                                frac * 100.0
                            ),
                            frac.clamp(0.0, 1.0) as f32,
                            pace.map(|w| (w, p.current.clone())),
                        )
                    }
                    _ => (job.waits.to_string(), 0.0, None),
                };
                let stop = job.stop.clone();
                row(t)
                    .id(("job", job.id as usize))
                    .role(gpui::Role::ProgressIndicator)
                    .aria_label(job.doing.clone())
                    .aria_value(words.clone())
                    .aria_numeric_value(f64::from(frac * 100.))
                    .aria_min_numeric_value(0.)
                    .aria_max_numeric_value(100.)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    // Not cut short: the end of the path names the folder.
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(naming(
                                        ("job-words", job.id as usize),
                                        job.doing.clone(),
                                        job.to.as_ref(),
                                        t,
                                        Self::going(cx),
                                    )),
                            )
                            .child(icon_button(
                                ("stop", job.id as usize),
                                Icon::Stop,
                                "Stop after the file it's on now",
                                true,
                                t,
                                move |_, _, _| stop.store(true, Ordering::Relaxed),
                            )),
                    )
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded(px(2.))
                            .bg(t.hover_strong)
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(frac))
                                    .rounded(px(2.))
                                    .bg(t.accent),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .text_xs()
                            .text_color(t.muted)
                            .child(div().flex_none().child(words))
                            .children(
                                pace.as_ref()
                                    .map(|(w, _)| div().flex_none().child(w.clone())),
                            )
                            .children(
                                pace.map(|(_, now)| div().flex_1().min_w_0().truncate().child(now)),
                            ),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// Runs an import as a transfer, telling the active pane how it went.
    pub(super) fn import(
        &mut self,
        from: (String, String, String),
        to: (String, String, String),
        pattern: &'static str,
        moving: bool,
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
        if let Err(e) = transfer::refuse_nested(from.0 == to.0, &from.1, &to.1) {
            tell.update(cx, |p, cx| p.tell(e, true, cx));
            return;
        }
        let id = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        self.jobs.push(Job {
            id,
            doing: format!("Importing photos into {}", place_words(&to.0, &to.2, &to.1)),
            to: Some(place_of(&to.0, &to.2, &to.1)),
            waits: LOOKING,
            progress: progress.clone(),
            stop: stop.clone(),
            rate: Default::default(),
            again: None,
        });
        let opts = Opts {
            moving,
            verify: prefs(cx).verify,
            stream: prefs(cx).stream_copies,
            direct: prefs(cx).direct_copies,
            at_once: None,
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
                    ferry_core::import::run_import(
                        &a,
                        &b,
                        &f,
                        &t,
                        pattern,
                        hidden,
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
                        let n = r.copied + r.moved;
                        let mut w = format!(
                            "{} {n} {} into {}.",
                            if moving {
                                "Imported and removed"
                            } else {
                                "Imported"
                            },
                            files(n),
                            ferry_core::platform::shown_on(&to.0, &to.1)
                        );
                        if r.cancelled {
                            w = format!("Stopped. {w}");
                        }
                        if r.already > 0 {
                            w += &format!(
                                " {} already there from before{}.",
                                r.already,
                                if moving {
                                    "; their originals were kept"
                                } else {
                                    ""
                                }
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
                // New dated folders under the target, and the originals gone when moving.
                for p in &this.every() {
                    p.update(cx, |p, cx| {
                        let under = |root: &str| {
                            let root = root.trim_end_matches('/');
                            p.path == root || p.path.starts_with(&format!("{root}/"))
                        };
                        if (p.src == to.0 && under(&to.1))
                            || (moving && p.src == from.0 && under(&from.1))
                        {
                            p.load(cx);
                        }
                    });
                }
                cx.notify();
            });
        })
        .detach();
        if ticking {
            Self::tick(cx);
        }
    }
}

/// The bytes a transfer had done at the moments it was shown lately: its speed is over these.
#[derive(Default)]
pub(super) struct Rate {
    seen: std::collections::VecDeque<(Instant, u64)>,
}

/// The speed is over this many seconds back, so it follows the transfer as it changes.
const RATE_SPAN: f64 = 4.0;

impl Rate {
    /// Adds `bytes` done at `now`; the speed (bytes a second) once it's been seen for a moment.
    pub(super) fn add(&mut self, now: Instant, bytes: u64) -> Option<f64> {
        // Bytes done going down: a new pass (a retry); the speed starts again.
        if self.seen.back().is_some_and(|&(_, b)| b > bytes) {
            self.seen.clear();
        }
        self.seen.push_back((now, bytes));
        while self
            .seen
            .front()
            .is_some_and(|&(at, _)| now.duration_since(at).as_secs_f64() > RATE_SPAN)
            && self.seen.len() > 2
        {
            self.seen.pop_front();
        }
        let (&(t0, b0), &(t1, b1)) = (self.seen.front()?, self.seen.back()?);
        let dt = t1.duration_since(t0).as_secs_f64();
        (dt >= 0.5).then(|| (b1 - b0) as f64 / dt)
    }
}

/// The speed, and the time left for `left` bytes at it: "12.5 MB/s, about 3 min left".
pub(super) fn pace_words(speed: f64, left: u64) -> String {
    let per = format!("{}/s", crate::folder::human_size(speed as u64));
    if speed < 1.0 || left == 0 {
        return per;
    }
    let secs = (left as f64 / speed).ceil() as u64;
    format!("{per}, {}", left_words(secs))
}

/// The time left: "about 3 min left".
pub(crate) fn left_words(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs} s left"),
        60..=3599 => format!("about {} min left", secs.div_ceil(60)),
        _ => format!("about {} h {} min left", secs / 3600, (secs % 3600) / 60),
    }
}

/// A copy or move to start: what goes where, how, and what was chosen for the names taken
/// there (None: not asked yet).
struct Go {
    src: String,
    paths: Vec<String>,
    into: Option<(String, String)>,
    moving: bool,
    replace: bool,
    resume: bool,
    choices: Option<transfer::Choices>,
    /// A folder to remove once it's empty, after its contents moved (folders combined).
    then_remove: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_speed_is_over_the_last_few_seconds() {
        let start = Instant::now();
        let mut r = Rate::default();
        assert_eq!(r.add(start, 0), None);
        // Too soon to tell.
        assert_eq!(r.add(start + Duration::from_millis(250), 1000), None);
        let s = r.add(start + Duration::from_secs(1), 4_000_000).unwrap();
        assert!((s - 4_000_000.0).abs() < 1.0);
        // Long after, only the last seconds count: 1 MB a second now.
        r.add(start + Duration::from_secs(10), 10_000_000);
        let s = r.add(start + Duration::from_secs(12), 12_000_000).unwrap();
        assert!((s - 1_000_000.0).abs() < 1.0, "{s}");
        // Done going down starts again.
        assert_eq!(r.add(start + Duration::from_secs(13), 5), None);
    }

    #[test]
    fn the_time_left_is_said_roughly() {
        assert_eq!(pace_words(1024.0 * 1024.0, 0), "1.0 MB/s");
        assert_eq!(
            pace_words(1024.0 * 1024.0, 30 * 1024 * 1024),
            "1.0 MB/s, 30 s left"
        );
        assert_eq!(
            pace_words(1024.0 * 1024.0, 150 * 1024 * 1024),
            "1.0 MB/s, about 3 min left"
        );
    }
}
