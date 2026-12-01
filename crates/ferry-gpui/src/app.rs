//! The window: the sidebar (the computer's places and disks, phones found and connected), one or
//! two panes, and the transfers running between them. Devices are looked for again every few
//! seconds (`devices::connect::look`, as the Tauri app does when it can't watch USB).

use crate::icons::Icon;
use crate::pane::{Pane, PaneEvent};
use crate::places::{self, Place};
use crate::theme::{theme, Theme};
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::device::dirname;
use ferry_core::devices::connect::{self, Devices, Info};
use ferry_core::state::AppState;
use ferry_core::transfer::{self, Opts, Progress, TransferReport};
use gpui::{div, prelude::*, px, Context, Entity, SharedString, Subscription, Window};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often devices are looked for.
const LOOK_EVERY: Duration = Duration::from_secs(3);

struct Job {
    id: u32,
    /// "Copying to Pixel 7", for the progress line.
    doing: String,
    progress: Arc<Mutex<Option<Progress>>>,
    stop: Arc<AtomicBool>,
}

/// What Copy or Cut put on the app's clipboard: paths on a device, to paste into a folder.
struct Clip {
    src: String,
    paths: Vec<String>,
    moving: bool,
}

pub struct Ferry {
    st: Arc<AppState>,
    panes: Vec<Entity<Pane>>,
    active: usize,
    places: Vec<Place>,
    devices: Devices,
    conns: Vec<Info>,
    /// Devices being connected, by their place on USB.
    connecting: HashSet<String>,
    /// Said under the sidebar's devices: a connection that failed, a device gone.
    note: Option<(String, bool)>,
    jobs: Vec<Job>,
    next_job: u32,
    clip: Option<Clip>,
    _subs: Vec<Subscription>,
}

impl Ferry {
    pub fn new(
        st: Arc<AppState>,
        start: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            cx.set_global(Theme::for_appearance(window.appearance()));
            cx.refresh_windows();
        });
        let first = cx.new(|cx| Pane::new(st.clone(), start, cx));
        let mut this = Ferry {
            st,
            panes: vec![],
            active: 0,
            places: places::usual(),
            devices: Devices::default(),
            conns: vec![],
            connecting: HashSet::new(),
            note: None,
            jobs: vec![],
            next_job: 1,
            clip: None,
            _subs: vec![appearance],
        };
        this.add_pane(first, cx);
        this.activate(0, window, cx);
        this.keep_looking(cx);
        this
    }

    fn add_pane(&mut self, pane: Entity<Pane>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(&pane, |this, pane, ev: &PaneEvent, cx| {
            this.pane_event(pane, ev, cx)
        });
        self._subs.push(sub);
        self.panes.push(pane);
    }

    fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = i;
        for (j, p) in self.panes.iter().enumerate() {
            p.update(cx, |p, cx| {
                p.active = i == j;
                cx.notify();
            });
        }
        if let Some(p) = self.panes.get(i) {
            p.read(cx).focus(window);
        }
        cx.notify();
    }

    fn active_pane(&self) -> Entity<Pane> {
        self.panes[self.active.min(self.panes.len() - 1)].clone()
    }

    /// One pane or two side by side.
    fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.len() > 1 {
            self.panes.truncate(1);
            self.activate(0, window, cx);
        } else {
            let (src, path) = {
                let p = self.active_pane();
                let p = p.read(cx);
                (p.src.clone(), p.path.clone())
            };
            let st = self.st.clone();
            let second = cx.new(|cx| {
                let mut p = Pane::new(st, path.clone(), cx);
                p.go(&src, path, cx);
                p
            });
            self.add_pane(second, cx);
            self.activate(1, window, cx);
        }
    }

    fn pane_event(&mut self, pane: Entity<Pane>, ev: &PaneEvent, cx: &mut Context<Self>) {
        let Some(i) = self.panes.iter().position(|p| *p == pane) else {
            return;
        };
        match ev {
            PaneEvent::Activated => {
                if self.active != i {
                    self.active = i;
                    for (j, p) in self.panes.iter().enumerate() {
                        p.update(cx, |p, cx| {
                            p.active = i == j;
                            cx.notify();
                        });
                    }
                }
            }
            PaneEvent::Changed { src, dir } => {
                for (j, p) in self.panes.iter().enumerate() {
                    if j != i {
                        let (src, dir) = (src.clone(), dir.clone());
                        p.update(cx, |p, cx| {
                            if p.src == src && p.path == dir {
                                p.load(cx);
                            }
                        });
                    }
                }
            }
            PaneEvent::Clip { paths, moving } => {
                let n = paths.len();
                let src = pane.read(cx).src.clone();
                self.clip = Some(Clip {
                    src,
                    paths: paths.clone(),
                    moving: *moving,
                });
                let words = format!(
                    "{} {n} {}: paste them into a folder.",
                    if *moving { "Cut" } else { "Copied" },
                    if n == 1 { "item" } else { "items" }
                );
                pane.update(cx, |p, cx| p.tell(words, false, cx));
            }
            PaneEvent::Paste => {
                let Some(clip) = self.clip.as_ref() else {
                    pane.update(cx, |p, cx| {
                        p.tell(
                            "Nothing is copied: select files and press Ctrl+C first.".into(),
                            true,
                            cx,
                        )
                    });
                    return;
                };
                let (src, paths, moving) = (clip.src.clone(), clip.paths.clone(), clip.moving);
                if moving {
                    self.clip = None;
                }
                self.transfer(src, paths, pane, moving, cx);
            }
            PaneEvent::ToOther { paths, moving } => {
                let Some(other) = self.panes.iter().find(|p| **p != pane).cloned() else {
                    pane.update(cx, |p, cx| {
                        p.tell(
                            "Open a second pane first (the split button, top left), to copy into it.".into(),
                            true,
                            cx,
                        )
                    });
                    return;
                };
                let src = pane.read(cx).src.clone();
                self.transfer(src, paths.clone(), other, *moving, cx);
            }
        }
    }

    /// Copies (or moves) `paths` on `src` into the folder `to` shows, in the background, with
    /// progress under the panes and a Stop button (`ferry_core::transfer::run_transfer`).
    fn transfer(
        &mut self,
        src: String,
        paths: Vec<String>,
        to: Entity<Pane>,
        moving: bool,
        cx: &mut Context<Self>,
    ) {
        let (to_src, to_dir, to_label) = {
            let t = to.read(cx);
            (t.src.clone(), t.path.clone(), t.label.clone())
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
        });
        let from_dirs: Vec<String> = paths.iter().map(|p| dirname(p)).collect();
        let opts = Opts {
            moving,
            ..Opts::default()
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
                let (words, error) = report_words(&done, moving);
                to.update(cx, |p, cx| p.tell(words, error, cx));
                // Both ends changed: the panes that show them list them again.
                for p in &this.panes {
                    p.update(cx, |p, cx| {
                        if (p.src == to_src && p.path == to_dir)
                            || (moving && p.src == src && from_dirs.contains(&p.path))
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
            // Shows the progress while any transfer runs.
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
    }

    /// Looks for devices now and every few seconds while the window is open.
    fn keep_looking(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            let Ok(st) = this.update(cx, |this, _| this.st.clone()) else {
                break;
            };
            let found = cx
                .background_executor()
                .spawn(async move {
                    let d = connect::look(&st);
                    (d, connect::connections(&st))
                })
                .await;
            if this
                .update(cx, |this, cx| this.found(found.0, found.1, cx))
                .is_err()
            {
                break;
            }
            cx.background_executor().timer(LOOK_EVERY).await;
        })
        .detach();
    }

    fn found(&mut self, devices: Devices, conns: Vec<Info>, cx: &mut Context<Self>) {
        for (id, name) in &devices.gone {
            self.note = Some((
                format!("{name} was disconnected: it's no longer on USB."),
                true,
            ));
            let home = places::home();
            for p in &self.panes {
                let (id, home) = (id.clone(), home.clone());
                p.update(cx, |p, cx| p.device_gone(&id, home, cx));
            }
        }
        self.devices = devices;
        self.conns = conns;
        cx.notify();
    }

    fn connect(
        &mut self,
        transport: String,
        which: String,
        serial: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let usb = format!("{transport}:{which}");
        if !self.connecting.insert(usb.clone()) {
            return;
        }
        self.note = None;
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            let got = cx
                .background_executor()
                .spawn(async move { connect::connect(&st2, &transport, Some(which), serial) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.connecting.remove(&usb);
                match got {
                    Ok(info) => {
                        this.conns = connect::connections(&st);
                        this.devices.found.retain(|f| f.usb != usb);
                        let pane = this.active_pane();
                        pane.update(cx, |p, cx| p.go(&info.id, info.default_dir.clone(), cx));
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn disconnect(&mut self, id: String, cx: &mut Context<Self>) {
        let st = self.st.clone();
        let home = places::home();
        for p in &self.panes {
            let (id, home) = (id.clone(), home.clone());
            p.update(cx, |p, cx| p.device_gone(&id, home, cx));
        }
        self.conns.retain(|c| c.id != id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            cx.background_executor()
                .spawn(async move { st2.close(&[id]) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.conns = connect::connections(&st);
                cx.notify();
            });
        })
        .detach();
    }

    fn go(&mut self, src: String, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane();
        pane.update(cx, |p, cx| p.go(&src, path, cx));
        pane.read(cx).focus(window);
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (here_src, here_path) = {
            let p = self.active_pane();
            let p = p.read(cx);
            (p.src.clone(), p.path.clone())
        };
        let heading = |words: &'static str| {
            div()
                .px_3()
                .pt_3()
                .pb_1()
                .text_xs()
                .text_color(t.muted)
                .child(words)
        };
        let item = |id: SharedString,
                    i: Icon,
                    name: String,
                    src: String,
                    path: String,
                    depth: usize,
                    cx: &mut Context<Self>| {
            let here = here_src == src && here_path == path;
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .mx_1()
                .pl(px(8. + depth as f32 * 14.))
                .pr_2()
                .h(px(26.))
                .rounded_md()
                .when(here, |d| d.bg(t.selected))
                .when(!here, |d| d.hover(|s| s.bg(t.hover)))
                .child(icon(i, t.muted))
                .child(div().flex_1().truncate().child(name))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.go(src.clone(), path.clone(), window, cx)
                }))
        };
        let mut side = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .w(px(220.))
            .flex_none()
            .h_full()
            .bg(t.side)
            .border_r_1()
            .border_color(t.line)
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(36.))
                    .child(icon_button(
                        "split",
                        Icon::Split,
                        if self.panes.len() > 1 {
                            "One pane"
                        } else {
                            "Two panes side by side"
                        },
                        true,
                        t,
                        cx.listener(|this, _, window, cx| this.toggle_split(window, cx)),
                    ))
                    .child(div().flex_1())
                    .child(icon_button(
                        "look",
                        Icon::Refresh,
                        "Look for devices and disks again",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            let st = this.st.clone();
                            cx.spawn(async move |this, cx| {
                                let found = cx
                                    .background_executor()
                                    .spawn(async move {
                                        (connect::look(&st), connect::connections(&st))
                                    })
                                    .await;
                                let _ =
                                    this.update(cx, |this, cx| this.found(found.0, found.1, cx));
                            })
                            .detach();
                        }),
                    )),
            )
            .child(heading(ferry_core::platform::COMPUTER));
        for (i, p) in self.places.iter().enumerate() {
            side = side.child(item(
                format!("place-{i}").into(),
                Icon::Folder,
                p.name.clone(),
                "mac".into(),
                p.path.clone(),
                0,
                cx,
            ));
        }
        for (i, (name, path)) in self.devices.drives.iter().enumerate() {
            side = side.child(item(
                format!("drive-{i}").into(),
                Icon::Drive,
                name.clone(),
                "mac".into(),
                path.clone(),
                0,
                cx,
            ));
        }
        side = side.child(heading("Devices"));
        for c in &self.conns {
            let id = c.id.clone();
            side = side.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(item(
                        format!("dev-{}", c.id).into(),
                        Icon::Phone,
                        format!("{} ({})", c.label, c.transport),
                        c.id.clone(),
                        c.default_dir.clone(),
                        0,
                        cx,
                    )))
                    .child(icon_button(
                        SharedString::from(format!("disconnect-{}", c.id)),
                        Icon::Eject,
                        format!("Disconnect {}", c.label),
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.disconnect(id.clone(), cx)),
                    )),
            );
            for (j, (name, path)) in c.quick_dirs.iter().enumerate() {
                side = side.child(item(
                    format!("dev-{}-{j}", c.id).into(),
                    Icon::Folder,
                    name.clone(),
                    c.id.clone(),
                    path.clone(),
                    1,
                    cx,
                ));
            }
        }
        for f in &self.devices.found {
            let busy = self.connecting.contains(&f.usb);
            let (transport, which, serial) =
                (f.transport.to_string(), f.which.clone(), f.serial.clone());
            side = side.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .mx_1()
                    .px_2()
                    .h(px(30.))
                    .child(icon(Icon::Phone, t.line))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.muted)
                            .child(format!("{} ({})", f.name, f.transport)),
                    )
                    .child(word_button(
                        SharedString::from(format!("connect-{}", f.usb)),
                        Some(Icon::Plug),
                        if busy { "Connecting…" } else { "Connect" },
                        !busy,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.connect(transport.clone(), which.clone(), serial.clone(), cx)
                        }),
                    )),
            );
        }
        if self.conns.is_empty() && self.devices.found.is_empty() {
            side = side.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(t.muted)
                    .child("Plug in a phone with a USB cable to see it here."),
            );
        }
        if self.devices.adb_waiting {
            side =
                side.child(div().px_3().py_1().text_xs().text_color(t.text).child(
                    "A phone is asking whether to allow this computer: allow it on the phone.",
                ));
        }
        if let Some((words, bad)) = &self.note {
            side = side.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(if *bad { t.danger } else { t.text })
                    .child(words.clone()),
            );
        }
        side
    }

    fn progress(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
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
                .bg(t.side)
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
}

/// What a transfer did, in words, and whether it went wrong.
fn report_words(done: &Result<TransferReport, String>, moving: bool) -> (String, bool) {
    match done {
        Err(e) => (e.clone(), true),
        Ok(r) => {
            let n = r.copied + r.moved;
            let verb = if moving { "Moved" } else { "Copied" };
            let mut words = if r.cancelled {
                format!("Stopped after {n} {}.", files(n))
            } else {
                format!("{verb} {n} {}.", files(n))
            };
            if !r.skipped.is_empty() {
                let list: Vec<String> = r
                    .skipped
                    .iter()
                    .take(3)
                    .map(|(name, why)| format!("{name} ({why})"))
                    .collect();
                words.push_str(&format!(
                    " {} skipped: {}{}",
                    r.skipped.len(),
                    list.join(", "),
                    if r.skipped.len() > 3 { ", …" } else { "." }
                ));
            }
            (words, !r.skipped.is_empty())
        }
    }
}

fn files(n: u32) -> &'static str {
    if n == 1 {
        "item"
    } else {
        "items"
    }
}

impl Render for Ferry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.panes.len();
        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(t.bg)
            .text_color(t.text)
            .text_sm()
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().flex().flex_row().children(
                        self.panes.iter().enumerate().map(|(i, p)| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .when(i + 1 < n, |d| d.border_r_1().border_color(t.line))
                                .child(p.clone())
                        }),
                    ))
                    .children(self.progress(cx)),
            )
    }
}
