//! Copies, moves and imports, run in the background with their progress and Stop.

use super::*;
use std::time::Instant;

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
        self.transfer_with(src, paths, to, None, moving, false, false, cx)
    }

    /// A copy or move; with `replace`, files already there are written over (backed up first);
    /// with `resume` (Retry), files already there with the same size count as done.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn transfer_with(
        &mut self,
        src: String,
        paths: Vec<String>,
        to: Entity<Pane>,
        into: Option<(String, String)>,
        moving: bool,
        replace: bool,
        resume: bool,
        cx: &mut Context<Self>,
    ) {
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
        if ferry_core::inside::is_inside(&to_dir) {
            to.update(cx, |p, cx| {
                p.tell(ferry_core::inside::NOT_INTO.into(), true, cx)
            });
            return;
        }
        // An archive's files stay in it: dragged or moved out, they're copied.
        let moving = moving && !paths.iter().any(|p| ferry_core::inside::is_inside(p));
        let devs = (self.st.source(Some(&src)), self.st.source(Some(&to_src)));
        let (a, b) = match devs {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                to.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let same = src == to_src;
        if same && paths.iter().all(|p| dirname(p) == to_dir) {
            to.update(cx, |p, cx| {
                p.tell("They're already in this folder.".into(), true, cx)
            });
            return;
        }
        let id = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        self.jobs.push(Job {
            id,
            doing: format!(
                "{} to {}",
                if moving { "Moving" } else { "Copying" },
                crate::pane::folder_name(&to_label, &to_dir)
            ),
            progress: progress.clone(),
            stop: stop.clone(),
            rate: Default::default(),
            again: Some(crate::pane::Again {
                src: src.clone(),
                paths: paths.clone(),
                to: (to_src.clone(), to_dir.clone()),
                moving,
                replace,
            }),
        });
        self.remember(cx);
        let from_dirs: Vec<String> = paths.iter().map(|p| dirname(p)).collect();
        let again_paths = paths.clone();
        let opts = Opts {
            moving,
            replace,
            resume,
            verify: prefs(cx).verify,
        };
        cx.notify();
        let ticking = self.jobs.len() == 1;
        cx.spawn(async move |this, cx| {
            let to_dir2 = to_dir.clone();
            let done = cx
                .background_executor()
                .spawn(async move {
                    transfer::run_transfer(&a, &b, same, id, &paths, &to_dir2, opts, &stop, |p| {
                        if let Ok(mut slot) = progress.lock() {
                            *slot = Some(p);
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.jobs.retain(|j| j.id != id);
                // Finished, stopped or failed: no longer kept for the next launch.
                this.remember(cx);
                if let Ok(r) = &done {
                    let what = report_words(&done, moving).0;
                    if !moving && !r.made.is_empty() {
                        this.undos.push((
                            what,
                            Undo::Copy {
                                to: to_src.clone(),
                                made: r.made.clone(),
                            },
                        ));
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
                        this.undos.push((what, u));
                    }
                }
                let (words, error) = report_words(&done, moving);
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
                });
                to.update(cx, |p, cx| p.tell_again(words, error, again, cx));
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
                let words = format!(
                    "{} {what} to {} wasn't finished when Ferry quit.",
                    if a.moving { "Moving" } else { "Copying" },
                    crate::pane::folder_name(ferry_core::platform::COMPUTER, &a.to.1)
                );
                card(t)
                    .id(("paused", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(words))
                    .child(
                        div()
                            .id(("resume-tip", i))
                            .tooltip(|_, cx| {
                                crate::widgets::Tip::view(
                                    "Go on with it: files already copied are counted as done"
                                        .into(),
                                    cx,
                                )
                            })
                            .child(word_button(
                                ("resume", i),
                                Some(Icon::Restore),
                                "Resume",
                                false,
                                t,
                                cx.listener(move |this, _, _, cx| this.resume(i, cx)),
                            )),
                    )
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
                    ))
            })
            .collect()
    }

    /// Runs paused copy `i` again, told about in the active pane.
    fn resume(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.paused.len() {
            return;
        }
        let a = self.paused.remove(i);
        let pane = self.active_pane();
        self.transfer_with(
            a.src,
            a.paths,
            pane,
            Some(a.to),
            a.moving,
            a.replace,
            true,
            cx,
        );
        self.remember(cx);
        cx.notify();
    }

    /// Shows the progress while any transfer runs.
    pub(super) fn tick(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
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
        })
        .detach();
    }

    /// Pane `pane` drew itself again: when its notice changed, the notifications are drawn
    /// again, and one that's done, an error or has Retry goes in the list of them.
    pub(super) fn notice_changed(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        let id = pane.entity_id();
        let state = pane.read(cx).notice_state();
        let key = state.as_ref().map(|s| s.0.clone()).unwrap_or_default();
        if self.notices_seen.get(&id) == Some(&key) {
            return;
        }
        if let Some((_, Some((words, error)))) = state {
            let place = pane.read(cx).label.clone();
            self.log(words, error, place);
        }
        if key.is_empty() {
            self.notices_seen.remove(&id);
        } else {
            self.notices_seen.insert(id, key);
        }
        cx.notify();
    }

    /// Takes what views told (`told.rs`): a card for each, and the list of notifications gets
    /// what's done or an error. A view's new note takes the place of its card before.
    pub(super) fn take_told(&mut self, cx: &mut Context<Self>) {
        // Taking them out tells this again: only take them when there are some.
        if cx.global::<crate::told::Told>().queue.is_empty() {
            return;
        }
        let queue = std::mem::take(&mut cx.global_mut::<crate::told::Told>().queue);
        for (from, note, place) in queue {
            self.told.retain(|c| c.0 != from);
            let Some(note) = note else {
                continue;
            };
            let working = crate::told::working(&note);
            if !working {
                self.log(note.0.clone(), note.1, place);
            }
            self.told_n += 1;
            let n = self.told_n;
            self.told.push((from, note, working, n));
            if !working {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(TOLD_FADES).await;
                    let _ = this.update(cx, |this, cx| {
                        this.told.retain(|c| c.3 != n);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// The cards for what views told: work going on, what's done and errors, each with Dismiss.
    fn told_cards(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme(cx);
        self.told
            .iter()
            .filter(|c| !self.history_open || c.2)
            .map(|(_, (words, error), working, n)| {
                let color = if *error {
                    t.danger
                } else if *working {
                    t.muted
                } else {
                    t.ok
                };
                let n = *n;
                card(t)
                    .id(("told", n as usize))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .border_color(gpui::Rgba { a: 0.45, ..color })
                    .text_color(color)
                    .child(div().flex_1().min_w_0().child(words.clone()))
                    .child(crate::widgets::icon_button(
                        ("told-dismiss", n as usize),
                        Icon::Close,
                        "Dismiss",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.told.retain(|c| c.3 != n);
                            cx.notify();
                        }),
                    ))
                    .into_any_element()
            })
            .collect()
    }

    /// Adds a notification to the list.
    fn log(&mut self, words: String, error: bool, place: String) {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.history.push_back(Logged {
            at,
            words,
            error,
            place,
        });
        while self.history.len() > HISTORY_MAX {
            self.history.pop_front();
        }
    }

    /// The list of notifications so far, newest first, with Clear and Close.
    fn history_card(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        use crate::scrollbar::Scrollbars;
        let t = theme(cx);
        let n = self.history.len();
        let rows: Vec<gpui::AnyElement> = self
            .history
            .iter()
            .rev()
            .enumerate()
            .map(|(i, l)| {
                // Its place in the list, oldest first, for its × to take it out.
                let at = n - 1 - i;
                let group = SharedString::from(format!("logged-{i}"));
                let says = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .text_xs()
                            .text_color(t.subtle)
                            .child(crate::folder::date(l.at))
                            .child(div().min_w_0().truncate().child(l.place.clone())),
                    )
                    .child(
                        div()
                            .text_color(if l.error { t.danger } else { t.text })
                            .child(l.words.clone()),
                    );
                div()
                    .id(("logged", i))
                    .group(group.clone())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .py_1p5()
                    .border_b_1()
                    .border_color(t.line)
                    .child(says)
                    // Shown on hovering the row.
                    .child(
                        div()
                            .flex_none()
                            .opacity(0.)
                            .group_hover(group, |s| s.opacity(1.))
                            .child(icon_button(
                                ("logged-drop", i),
                                Icon::Close,
                                "Remove",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(l) = this.history.remove(at) {
                                        let tabs: Vec<Entity<Pane>> =
                                            this.tabs.iter().flatten().cloned().collect();
                                        for tab in tabs {
                                            tab.update(cx, |p, cx| p.forget_notice(&l.words, cx));
                                        }
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        card(t)
            .id("history")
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
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Notifications"),
                    )
                    .child(icon_button(
                        "history-clear",
                        Icon::Clear,
                        "Clear the list",
                        !empty,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.history.clear();
                            cx.notify();
                        }),
                    ))
                    .child(icon_button(
                        "history-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.history_open = false;
                            cx.notify();
                        }),
                    )),
            )
            .child(if empty {
                div()
                    .py_2()
                    .text_color(t.muted)
                    .child("No notifications yet.")
                    .into_any_element()
            } else {
                div()
                    .id("history-rows")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows)
                    .scrollbars()
                    .into_any_element()
            })
            .into_any_element()
    }

    /// The notifications, a stack at the window's bottom right, newest at the bottom, scrolled
    /// when there are more than fit: the copies left unfinished at the last quit, each transfer
    /// running, and each tab's notice (a tab not shown's too, so its work isn't lost from view).
    pub(super) fn notifications(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use crate::scrollbar::Scrollbars;
        let mut cards: Vec<gpui::AnyElement> = vec![];
        if self.history_open {
            cards.push(self.history_card(cx));
        }
        cards.extend(
            self.paused_rows(cx)
                .into_iter()
                .map(|r| r.into_any_element()),
        );
        cards.extend(self.progress(cx));
        cards.extend(self.told_cards(cx));
        let tabs: Vec<Entity<Pane>> = self.tabs.iter().flatten().cloned().collect();
        for (k, tab) in tabs.into_iter().enumerate() {
            // The list open shows what a notice says: only those with more get a card.
            if self.history_open && tab.read(cx).notice_only_says() {
                continue;
            }
            if let Some(note) = tab.update(cx, |p, cx| p.notice_line(cx)) {
                // Each in its own id, as the panes' buttons are named alike.
                cards.push(div().id(("note", k)).child(note).into_any_element());
            }
        }
        if cards.is_empty() {
            return None;
        }
        Some(
            div()
                .absolute()
                .right(px(12.))
                .bottom(px(36.))
                .w(px(380.))
                .max_w(gpui::relative(0.9))
                .child(
                    div()
                        .id("notifications")
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .occlude()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_1()
                        .children(cards)
                        .scrollbars(),
                )
                .into_any_element(),
        )
    }

    /// A card for each transfer running: what it does, how far it is, its speed and the time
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
                    _ => ("Looking at what to copy…".to_string(), 0.0, None),
                };
                let stop = job.stop.clone();
                card(t)
                    .id(("job", job.id as usize))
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
                                    .truncate()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(job.doing.clone()),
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
            doing: format!(
                "Importing photos into {}",
                crate::pane::folder_name(&to.2, &to.1)
            ),
            progress: progress.clone(),
            stop: stop.clone(),
            rate: Default::default(),
            again: None,
        });
        let opts = Opts {
            moving,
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
                            to.1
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
                tell.update(cx, |p, cx| p.tell(words, error, cx));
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

/// How long a card for what a view told stays, as a pane's notice does.
const TOLD_FADES: std::time::Duration = std::time::Duration::from_secs(10);

/// The notifications kept in the list, the oldest going first.
pub(super) const HISTORY_MAX: usize = 200;

/// A notification kept in the list: when (Unix seconds), what it said, whether it was an error,
/// and the device it was on.
pub(super) struct Logged {
    at: i64,
    words: String,
    error: bool,
    place: String,
}

/// A notification's card in the stack at the window's bottom right.
pub(super) fn card(t: crate::theme::Theme) -> gpui::Div {
    div()
        .w_full()
        .px_3()
        .py_2()
        .rounded(crate::theme::size::r8())
        .border_1()
        .border_color(t.line)
        .bg(t.overlay)
        .shadow(t.floating())
        .text_sm()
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
    let when = match secs {
        0..=59 => format!("{secs} s left"),
        60..=3599 => format!("about {} min left", secs.div_ceil(60)),
        _ => format!("about {} h {} min left", secs / 3600, (secs % 3600) / 60),
    };
    format!("{per}, {when}")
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
