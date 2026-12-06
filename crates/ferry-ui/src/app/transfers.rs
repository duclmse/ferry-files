//! Copies, moves and imports, run in the background with their progress and Stop.

use super::*;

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
            if a.src == "mac" && a.to.0 == "mac" && !v.contains(a) {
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
                div()
                    .id(("paused", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(30.))
                    .border_t_1()
                    .border_color(t.line)
                    .child(div().flex_1().min_w_0().truncate().child(words))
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

    pub(super) fn progress(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = theme(cx);
        let job = self.jobs.first()?;
        let p = job.progress.lock().ok()?.clone();
        let words = match &p {
            Some(p) if p.files_total > 0 => {
                let pct = if p.bytes_total > 0 {
                    p.bytes_done as f64 * 100.0 / p.bytes_total as f64
                } else {
                    p.files_done as f64 * 100.0 / p.files_total as f64
                };
                format!(
                    "{}: {} of {} files, {:.0}%  {}",
                    job.doing, p.files_done, p.files_total, pct, p.current
                )
            }
            _ => format!("{}: looking at what to copy…", job.doing),
        };
        let more = self.jobs.len() - 1;
        let stop = job.stop.clone();
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .h(px(30.))
                .border_t_1()
                .border_color(t.line)
                .child(div().flex_1().truncate().child(words))
                .when(more > 0, |d| {
                    d.child(div().text_color(t.muted).child(format!("and {more} more")))
                })
                .child(icon_button(
                    "stop",
                    Icon::Stop,
                    "Stop after the file it's on now",
                    true,
                    t,
                    move |_, _, _| stop.store(true, Ordering::Relaxed),
                )),
        )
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
