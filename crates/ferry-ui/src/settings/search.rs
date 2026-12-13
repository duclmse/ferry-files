//! Settings > Search: fsd, the fs project's search daemon, as a service (ferry-core's
//! `fsd_service`): whether it's there and how far its index is, Install and Remove, and the
//! folders it indexes and what it leaves out. Ferry only changes a service it installed.

use super::*;
use crate::editor::{Editor, EditorEvent};
use crate::text_field::{FieldEvent, TextField};
use ferry_core::fsd_service::{self as svc, FsdSettings, FsdStatus};
use ferry_core::platform::shown;

/// What the Search tab holds.
#[derive(Default)]
pub(super) struct Search {
    status: Option<FsdStatus>,
    settings: Option<FsdSettings>,
    busy: bool,
    pub(super) field: Option<(gpui::Entity<TextField>, gpui::Subscription)>,
    /// The field for a folder to add is shown: + was clicked.
    adding: bool,
    /// What fsd leaves out, a pattern a line, saved with ⌘S or Save.
    skip_box: Option<(gpui::Entity<Editor>, [gpui::Subscription; 2])>,
    /// The info button is on: how Ferry Service is doing is shown.
    info: bool,
    /// Where its memory goes, once asked (None inside: it isn't running).
    memory: Option<Result<Option<svc::FsdMemory>, String>>,
    /// The HTTP port, saved with Enter.
    port: Option<(gpui::Entity<TextField>, gpui::Subscription)>,
}

impl SettingsView {
    /// Reads fsd's state and settings, in the background: what's on this computer first, so the
    /// tab shows at once, then what fsd says, which can take a while.
    pub(super) fn load_search(&mut self, cx: &mut Context<Self>) {
        if self.search.field.is_none() {
            let f = cx.new(|cx| {
                let mut f = TextField::new("", 0..0, cx);
                f.set_hint("A folder to index, as a full path");
                f
            });
            let sub = cx.subscribe(&f, |this, f, ev: &FieldEvent, cx| match ev {
                FieldEvent::Submit(t) => {
                    let t = t.trim().to_string();
                    f.update(cx, |f, cx| f.set_text("", cx));
                    this.search.adding = false;
                    this.add_folder(t, cx);
                    cx.notify();
                }
                FieldEvent::Cancel => {
                    f.update(cx, |f, cx| f.set_text("", cx));
                    this.search.adding = false;
                    cx.notify();
                }
                FieldEvent::Changed(_) => {}
            });
            self.search.field = Some((f, sub));
        }
        if self.search.port.is_none() {
            let f = cx.new(|cx| {
                let mut f = TextField::new("", 0..0, cx);
                f.set_hint("7700");
                f
            });
            let sub = cx.subscribe(&f, |this, _, ev: &FieldEvent, cx| match ev {
                FieldEvent::Submit(t) => this.set_port(t, cx),
                FieldEvent::Cancel => this.fill_port(cx),
                FieldEvent::Changed(_) => {}
            });
            self.search.port = Some((f, sub));
        }
        if self.search.info {
            self.load_memory(cx);
        }
        cx.spawn(async move |this, cx| {
            let (here, settings) = cx
                .background_executor()
                .spawn(async { (svc::status_here(), svc::settings()) })
                .await;
            let asked = this.update(cx, |this, cx| {
                // An earlier answer from fsd stays until this one's comes.
                if this.search.status.is_none() {
                    this.search.status = Some(here);
                }
                match settings {
                    Ok(s) => {
                        this.search.settings = Some(s.settings);
                        this.fill_skip_box(cx);
                        this.fill_port(cx);
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
            if asked.is_err() {
                return;
            }
            let status = cx
                .background_executor()
                .spawn(async { svc::status() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.search.status = Some(status);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks Ferry Service where its memory goes, in the background, for the info shown.
    fn load_memory(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async { svc::memory() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.search.memory = Some(got);
                cx.notify();
            });
        })
        .detach();
    }

    /// How Ferry Service is doing, under the info button: its files, its memory and its process.
    fn info_box(&self, st: &FsdStatus, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let size = crate::folder::human_size;
        let mut rows: Vec<(&'static str, gpui::AnyElement)> = vec![];
        let mut line = |label, text: String| {
            rows.push((label, div().child(text).into_any_element()));
        };
        let state = match st.state {
            "ready" => "Running, index complete",
            "indexing" => "Running, indexing",
            "off" => "Not running",
            "asking" => "Asking…",
            _ => "Unknown: this build can't ask it",
        };
        line("Status", state.to_string());
        let mem = match &self.search.memory {
            Some(Ok(Some(m))) => Some(m),
            _ => None,
        };
        let entries = mem.map_or(st.entries, |m| m.entries);
        if st.state != "off" && st.state != "asking" {
            let mut files = format!("{entries} files and folders");
            if let Some(m) = mem.filter(|m| m.dead_entries > 0) {
                files.push_str(&format!(
                    " ({} removed, still holding room until it tidies up)",
                    m.dead_entries
                ));
            }
            line("Indexed", files);
            line("Folders", st.roots.len().to_string());
        }
        match &self.search.memory {
            None if st.state != "off" => line("Memory", "Asking…".into()),
            Some(Err(e)) => line("Memory", format!("Couldn't ask: {e}")),
            _ => {}
        }
        if let Some(m) = mem {
            if m.process_bytes > 0 {
                let mut used = size(m.process_bytes);
                if m.peak_bytes > 0 {
                    used.push_str(&format!(
                        " (at most {} since it started)",
                        size(m.peak_bytes)
                    ));
                }
                line("Memory", used);
                if m.entries > 0 {
                    line(
                        "Per file",
                        format!("{:.0} bytes", m.process_bytes as f64 / m.entries as f64),
                    );
                }
            }
            let held: u64 = m.parts.iter().map(|p| p.2).sum();
            if held > 0 {
                line("Index", format!("{} in memory", size(held)));
            }
            line(
                "Kept in",
                match m.store.as_str() {
                    "memory" => "memory".to_string(),
                    "sqlite" => "an SQLite database on disk".to_string(),
                    s => s.to_string(),
                },
            );
            if m.fulltext_docs > 0 {
                line("Text read", format!("{} files", m.fulltext_docs));
            }
        }
        if let Some(a) = &st.daemon {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            line("Running for", svc::running_for(a.started_secs, now));
            line(
                "Process",
                if a.system_service {
                    format!("{}, for every user", a.pid)
                } else {
                    a.pid.to_string()
                },
            );
            line("Version", a.version.clone());
        }
        let native = |p: &str| ferry_core::platform::native(p).display().to_string();
        let mut link = |label, id: &'static str, path: &str, file: bool, cx: &mut Context<Self>| {
            rows.push((
                label,
                path_link(id, native(path), path, file, cx).into_any_element(),
            ));
        };
        link("Settings", "fsd-info-config", &st.config, true, cx);
        if let Some(l) = &st.logs {
            link("Logs", "fsd-info-logs", l, false, cx);
        }
        if let Some(e) = &st.exe {
            link("Program", "fsd-info-exe", e, true, cx);
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(t.line)
            .rounded(crate::theme::size::r6())
            .text_xs()
            .children(rows.into_iter().map(|(label, value)| {
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(
                        div()
                            .w(px(90.))
                            .flex_none()
                            .text_color(t.muted)
                            .child(label),
                    )
                    .child(div().flex_1().min_w_0().flex().child(value))
            }))
    }

    /// Install or Remove, once asked in the ask dialog, or Restart or Index again, which change
    /// nothing kept.
    fn service(&mut self, what: &'static str, cx: &mut Context<Self>) {
        let again = self.search.status.as_ref().is_some_and(|s| s.ours);
        let (title, body, yes, icon) = match what {
            "install" if again => (
                "Install Ferry Service again?",
                "It's installed again from this copy of Ferry Files and restarts. Its settings                  and index stay.",
                "Reinstall",
                Icon::Plug,
            ),
            "install" => (
                "Install Ferry Service?",
                "It runs in the background as a service and indexes the folders below, so                  searches find files at once.",
                "Install",
                Icon::Plug,
            ),
            "remove" => (
                "Remove Ferry Service?",
                "It stops and isn't started again. Its settings and index stay, for installing                  it again.",
                "Remove",
                Icon::Trash,
            ),
            _ => return self.service_now(what, cx),
        };
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(title, body, yes, move |_, cx| {
            let _ = me.update(cx, |this, cx| this.service_now(what, cx));
        })
        .icon(icon)
        .show(cx);
    }

    fn service_now(&mut self, what: &'static str, cx: &mut Context<Self>) {
        self.search.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    match what {
                        "install" => svc::install(),
                        "restart" => svc::restart(),
                        "reindex" => svc::reindex(),
                        _ => svc::uninstall(),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.search.busy = false;
                match done {
                    Ok(s) => {
                        this.search.status = Some(s);
                        this.note = Some((
                            match what {
                                "install" => {
                                    "Ferry Service is installed and starting. It indexes the folders below."
                                }
                                "restart" => "Ferry Service is restarting with its settings.",
                                "reindex" => {
                                    "Ferry Service is indexing its folders again. Searches work \
                                     meanwhile, and find what it missed once it's done."
                                }
                                _ => "Ferry Service is removed. Its settings and index stay.",
                            }
                            .into(),
                            false,
                        ));
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Has fsd tidy its index now, and says what went.
    fn tidy_now(&mut self, cx: &mut Context<Self>) {
        self.search.busy = true;
        self.note = Some(("Tidying the index…".into(), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async { svc::tidy_index() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.search.busy = false;
                this.note = Some(match done {
                    Ok(words) => (words, false),
                    Err(e) => (e, true),
                });
                // The counts and memory shown change with it.
                if this.search.info {
                    this.load_memory(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens Full Disk Access in System Settings and shows fsd in Finder, to be dragged in.
    fn allow_fsd(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async { svc::allow() }).await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(Some(exe)) => cx.reveal_path(&exe),
                    Ok(None) => {}
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The left-out box shows the patterns as saved (tidied: blanks and repeats gone), unless
    /// it holds changes not saved yet.
    fn fill_skip_box(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.search.settings else {
            return;
        };
        let text = s.skip.join("\n");
        if let Some((b, _)) = &self.search.skip_box {
            let b = b.read(cx);
            if b.is_dirty() || b.all_text() == text {
                return;
            }
        }
        let b = cx.new(|cx| Editor::text_box(text, cx));
        let sub = cx.subscribe(&b, |this, b, ev: &EditorEvent, cx| {
            if let EditorEvent::Saved = ev {
                let lines: Vec<String> = b
                    .read(cx)
                    .all_text()
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                // Saved: filled again with the list as fsd keeps it.
                this.search.skip_box = None;
                this.change(move |s| s.skip = lines, cx);
            }
        });
        // Typing shows or hides Save.
        let seen = cx.observe(&b, |_, _, cx| cx.notify());
        self.search.skip_box = Some((b, [sub, seen]));
    }

    fn change(&mut self, f: impl FnOnce(&mut FsdSettings), cx: &mut Context<Self>) {
        let Some(mut s) = self.search.settings.clone() else {
            return;
        };
        f(&mut s);
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { svc::set_settings(&s) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(saved) => {
                        this.search.settings = Some(saved.settings);
                        this.note = Some((saved.note, false));
                        this.fill_skip_box(cx);
                        this.fill_port(cx);
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The port box, showing the port saved.
    fn fill_port(&mut self, cx: &mut Context<Self>) {
        let (Some((f, _)), Some(s)) = (&self.search.port, &self.search.settings) else {
            return;
        };
        let port = s.http.port.to_string();
        f.update(cx, |f, cx| f.set_text(&port, cx));
    }

    /// Saves the port typed, when it is one.
    fn set_port(&mut self, typed: &str, cx: &mut Context<Self>) {
        match typed.trim().parse::<u16>() {
            Ok(p) if p > 0 => {
                if self
                    .search
                    .settings
                    .as_ref()
                    .is_some_and(|s| s.http.port != p)
                {
                    self.change(move |s| s.http.port = p, cx);
                }
            }
            _ => {
                self.note = Some((
                    format!(
                        "“{}” isn't a port. Type a number from 1 to 65535.",
                        typed.trim()
                    ),
                    true,
                ));
                self.fill_port(cx);
                cx.notify();
            }
        }
    }

    fn add_folder(&mut self, path: String, cx: &mut Context<Self>) {
        if path.is_empty() {
            return;
        }
        let path = if path.starts_with('/') {
            path
        } else {
            ferry_core::platform::app_path(std::path::Path::new(&path))
        };
        self.change(
            move |s| {
                if !s.folders.contains(&path) {
                    s.folders.push(path)
                }
            },
            cx,
        );
    }

    /// Everything file lists (.efu) picked on the computer, for fsd to find their files too.
    fn add_lists(&mut self, cx: &mut Context<Self>) {
        let picked = crate::browse::paths_of(
            cx,
            gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("Add".into()),
            },
            crate::browse::FILE_LISTS,
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(got))) = picked.await else {
                return;
            };
            let (lists, other): (Vec<_>, Vec<_>) = got
                .iter()
                .partition(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("efu")));
            let lists: Vec<String> = lists
                .into_iter()
                .map(|p| ferry_core::platform::app_path(p))
                .collect();
            let _ = this.update(cx, |this, cx| {
                if !other.is_empty() {
                    this.note = Some((
                        "Only Everything file lists (.efu) can be added there.".into(),
                        true,
                    ));
                    cx.notify();
                }
                if lists.is_empty() {
                    return;
                }
                this.change(
                    move |s| {
                        for l in lists {
                            if !s.lists.contains(&l) {
                                s.lists.push(l)
                            }
                        }
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// A folder of web pages picked on the computer, for Ferry Service to serve over HTTP.
    fn serve_folder(&mut self, cx: &mut Context<Self>) {
        let picked = crate::browse::paths(
            cx,
            gpui::PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Serve".into()),
            },
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(got))) = picked.await else {
                return;
            };
            let Some(dir) = got.first().map(|p| ferry_core::platform::app_path(p)) else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.change(move |s| s.web_dir = Some(dir), cx);
            });
        })
        .detach();
    }

    pub(super) fn search_tab(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let Some(st) = &self.search.status else {
            return div()
                .p_4()
                .text_color(t.muted)
                .child("Asking Ferry Service…")
                .into_any_element();
        };
        let state = match st.state {
            "ready" => format!(
                "Ferry Service is running: {} files and folders in its index.",
                st.entries
            ),
            "indexing" => format!("Ferry Service is indexing: {} so far.", st.entries),
            "off" => "Ferry Service isn't running.".to_string(),
            "asking" => "Asking Ferry Service…".to_string(),
            _ => "This build can't ask Ferry Service.".to_string(),
        };
        let service = match (&st.service, st.ours) {
            (None, _) => "It isn't installed as a service.".to_string(),
            (Some(p), true) => format!("Installed ({p})."),
            (Some(p), false) => format!(
                "Installed as a service with its own settings ({p}): Ferry Files searches with \
                 it and leaves it as it is."
            ),
        };
        let check = |id: &'static str,
                     on: bool,
                     words: &'static str,
                     flip: fn(&mut FsdSettings),
                     cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .py_1()
                .child(crate::widgets::check_box(on, t))
                .child(words)
                .on_click(cx.listener(move |this, _, _, cx| this.change(flip, cx)))
        };
        let can_change = st.service.is_none() || st.ours;
        div()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().child(state))
            .child(div().text_color(t.muted).child(service))
            // Which process, its files and its program are for working on Ferry, not for users.
            .when_some(st.daemon.as_ref().filter(|_| DEV), |d, a| {
                d.child(div().text_xs().text_color(t.muted).child(about(a)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child(format!("Settings: {}", a.config)),
                    )
                    .when(!a.extensions.is_empty(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(t.muted)
                                .child(format!("Extensions: {}", a.extensions.join(", "))),
                        )
                    })
            })
            .children(st.daemon.iter().flat_map(|a| &a.extension_problems).map(|p| {
                div()
                    .text_xs()
                    .text_color(t.warn)
                    .child(format!("Extension not loaded: {p}"))
            }))
            .when_some(st.problem.clone(), |d, p| {
                d.child(div().text_color(t.danger).child(p))
            })
            .children(
                st.warnings
                    .iter()
                    .map(|w| div().text_color(t.warn).child(w.clone())),
            )
            .children(
                match &st.exe {
                    Some(e) => DEV.then(|| format!("The Ferry Service program: {e}")),
                    None => Some("The Ferry Service program isn't on this computer.".to_string()),
                }
                .map(|l| div().text_xs().text_color(t.muted).child(l)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .when(can_change, |d| {
                        d.child(word_button(
                            "fsd-install",
                            Some(Icon::Plug),
                            if st.ours { "Reinstall…" } else { "Install…" },
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                if !this.search.busy {
                                    this.service("install", cx)
                                }
                            }),
                        ))
                    })
                    .when(st.ours, |d| {
                        d.child(icon_button(
                            "fsd-restart",
                            Icon::Restore,
                            "Restart Ferry Service",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                if !this.search.busy {
                                    this.service("restart", cx)
                                }
                            }),
                        ))
                    })
                    .when(st.ours, |d| {
                        d.child(icon_button(
                            "fsd-remove",
                            Icon::Trash,
                            "Remove Ferry Service…",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                if !this.search.busy {
                                    this.service("remove", cx)
                                }
                            }),
                        ))
                    })
                    .when(st.daemon.is_some(), |d| {
                        d.child(icon_button(
                            "fsd-reindex",
                            Icon::Database,
                            "Index again",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                if !this.search.busy {
                                    this.service("reindex", cx)
                                }
                            }),
                        ))
                    })
                    .when(st.daemon.is_some(), |d| {
                        d.child(icon_button(
                            "fsd-tidy-now",
                            Icon::Clear,
                            "Tidy the index now: drop what's left out or no longer in its folders",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                if !this.search.busy {
                                    this.tidy_now(cx)
                                }
                            }),
                        ))
                    })
                    .when_some(st.logs.clone(), |d, logs| {
                        d.child(icon_button(
                            "fsd-logs",
                            Icon::FileText,
                            "Show Ferry Service's logs",
                            true,
                            t,
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(SettingsEvent::ShowFolder(logs.clone()))
                            }),
                        ))
                    })
                    .child(icon_button(
                        "fsd-info",
                        Icon::Info,
                        if self.search.info {
                            "Hide how Ferry Service is doing"
                        } else {
                            "How Ferry Service is doing: its files, memory and process"
                        },
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.search.info = !this.search.info;
                            if this.search.info {
                                this.search.memory = None;
                                this.load_memory(cx);
                            }
                            cx.notify();
                        }),
                    ))
                    .child(icon_button(
                        "fsd-again",
                        Icon::Refresh,
                        "Ask Ferry Service again",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.load_search(cx)),
                    )),
            )
            .when(self.search.info, |d| d.child(self.info_box(st, cx)))
            .when_some(mac_hint(st), |d, h| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_2()
                        .child(div().flex_1().text_xs().text_color(t.muted).child(h))
                        .when(!st.outdated, |d| {
                            d.child(word_button(
                                "fsd-allow",
                                Some(Icon::Lock),
                                "Open Full Disk Access",
                                false,
                                t,
                                cx.listener(|this, _, _, cx| this.allow_fsd(cx)),
                            ))
                        }),
                )
            })
            .when(self.search.busy, |d| {
                d.child(div().text_color(t.muted).child("Working…"))
            })
            .when_some(
                self.search.settings.clone().filter(|_| can_change),
                |d, s| {
                    let adding = self.search.adding;
                    let field = self.search.field.as_ref().map(|f| f.0.clone());
                    let to_focus = field.clone();
                    let rows = s.folders.len();
                    d.child(
                        div()
                            .pt_2()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().text_color(t.muted).child("Folders it indexes"))
                            .child(icon_button(
                                "fsd-add-folder",
                                if adding { Icon::Close } else { Icon::Plus },
                                if adding {
                                    "Don't add a folder"
                                } else {
                                    "Add a folder to index…"
                                },
                                true,
                                t,
                                cx.listener(move |this, _, window, cx| {
                                    this.search.adding = !this.search.adding;
                                    if let Some(f) = &to_focus {
                                        if this.search.adding {
                                            window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx));
                                        } else {
                                            f.update(cx, |f, cx| f.set_text("", cx));
                                        }
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
                    .children(field.filter(|_| adding).map(|f| div().flex().flex_col().child(f)))
                    // The folders in a table, a row each.
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .border_1()
                            .border_color(t.line)
                            .rounded(crate::theme::size::r6())
                            .overflow_hidden()
                            .when(rows == 0, |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .py_1()
                                        .text_color(t.muted)
                                        .child("No folders: add one with +."),
                                )
                            })
                            .children(s.folders.iter().enumerate().map(|(i, f)| {
                                let gone = f.clone();
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .px_2()
                                    .py_0p5()
                                    .when(i + 1 < rows, |d| d.border_b_1().border_color(t.line))
                                    .child(
                                        path_link(("fsd-folder-path", i), shown(f), f, false, cx)
                                            .flex_1(),
                                    )
                                    .child(icon_button(
                                        ("fsd-folder", i),
                                        Icon::Close,
                                        "Don't index this folder",
                                        true,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            let gone = gone.clone();
                                            this.change(
                                                move |s| s.folders.retain(|x| *x != gone),
                                                cx,
                                            )
                                        }),
                                    ))
                            })),
                    )
                        .child(
                            div()
                                .pt_2()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .text_color(t.muted)
                                        .child("Everything file lists"),
                                )
                                .child(icon_button(
                                    "fsd-add-list",
                                    Icon::FilePlus,
                                    "Add an Everything file list (.efu), so Ferry Service finds its files too…",
                                    true,
                                    t,
                                    cx.listener(|this, _, _, cx| this.add_lists(cx)),
                                )),
                        )
                        .child(div().text_xs().text_color(t.muted).child(
                            "Files listed in .efu files are found as if they were here: catalogues \
                             of other drives and computers. A list is read again when it changes.",
                        ))
                        .children(s.lists.iter().enumerate().map(|(i, f)| {
                            let gone = f.clone();
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    path_link(("fsd-list-path", i), shown(f), f, true, cx)
                                        .flex_1(),
                                )
                                .child(icon_button(
                                    ("fsd-list", i),
                                    Icon::Close,
                                    "Stop finding this list's files",
                                    true,
                                    t,
                                    cx.listener(move |this, _, _, cx| {
                                        let gone = gone.clone();
                                        this.change(move |s| s.lists.retain(|x| *x != gone), cx)
                                    }),
                                ))
                        }))
                        .child(
                            div()
                                .pt_2()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().text_color(t.muted).child("Web pages"))
                                .child(icon_button(
                                    "fsd-web-pick",
                                    Icon::FolderPlus,
                                    if s.web_dir.is_some() {
                                        "Serve another folder of web pages…"
                                    } else {
                                        "Serve a folder of web pages…"
                                    },
                                    true,
                                    t,
                                    cx.listener(|this, _, _, cx| this.serve_folder(cx)),
                                )),
                        )
                        .child(div().text_xs().text_color(t.muted).child(
                            "Ferry Service serves the folder's index.html and the files beside it \
                             at its HTTP address, without a token: put nothing there you wouldn't \
                             show anyone who can reach it.",
                        ))
                        .children(s.web_dir.as_ref().map(|dir| {
                            let address = s.web_address.clone();
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(path_link("fsd-web-path", shown(dir), dir, false, cx).flex_1())
                                .child(
                                    div()
                                        .id("fsd-web-address")
                                        .cursor_pointer()
                                        .text_color(t.accent)
                                        .hover(|d| d.underline())
                                        .child(address.clone())
                                        .on_click(move |_, _, _| {
                                            let _ = ferry_core::platform::open_url(&address);
                                        }),
                                )
                                .child(icon_button(
                                    "fsd-web-stop",
                                    Icon::Close,
                                    "Stop serving this folder",
                                    true,
                                    t,
                                    cx.listener(|this, _, _, cx| {
                                        this.change(|s| s.web_dir = None, cx)
                                    }),
                                ))
                        }))
                        .child(self.http_part(&s, cx))
                        .child(check(
                            "fsd-hidden",
                            s.hidden,
                            "Leave out hidden files and folders",
                            |s| s.hidden = !s.hidden,
                            cx,
                        ))
                        .child(check(
                            "fsd-text",
                            s.text,
                            "Find the words inside text files (reads them)",
                            |s| s.text = !s.text,
                            cx,
                        ))
                        .child(check(
                            "fsd-tidy",
                            s.tidy,
                            "Tidy the index once a day: drop what's left out or no longer in these folders",
                            |s| s.tidy = !s.tidy,
                            cx,
                        ))
                        .children(self.search.skip_box.as_ref().map(|(b, _)| {
                            let dirty = b.read(cx).is_dirty();
                            let b = b.clone();
                            let saver = b.clone();
                            div()
                                .pt_2()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(div().flex_1().text_color(t.muted).child(
                                            "Left out: a pattern a line, such as **/node_modules/**",
                                        ))
                                        .when(dirty, |d| {
                                            d.child(word_button(
                                                "fsd-skip-save",
                                                None,
                                                "Save",
                                                true,
                                                t,
                                                move |_, window, cx| {
                                                    saver.update(cx, |e, cx| e.keep(window, cx))
                                                },
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .h(px(180.))
                                        .flex()
                                        .flex_col()
                                        .border_1()
                                        .border_color(t.line)
                                        .rounded(crate::theme::size::r4())
                                        .overflow_hidden()
                                        .child(b),
                                )
                        }))
                },
            )
            .into_any_element()
    }
}

/// Whether this is a debug build: it shows what's only for working on Ferry.
const DEV: bool = cfg!(debug_assertions);

/// The fsd answering in a line: its version, process, how long it has run and for whom (its
/// settings file goes on a line of its own).
impl SettingsView {
    /// fsd's HTTP server: on or off, its port and address, who can reach it, what needs the
    /// token. fsd takes these when it restarts, as the note after saving says.
    fn http_part(&self, s: &FsdSettings, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let h = s.http;
        let check = |id: &'static str,
                     on: bool,
                     words: &'static str,
                     flip: fn(&mut FsdSettings),
                     cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .py_1()
                .child(crate::widgets::check_box(on, t))
                .child(words)
                .on_click(cx.listener(move |this, _, _, cx| this.change(flip, cx)))
        };
        let address = s.web_address.clone();
        let port = self.search.port.as_ref().map(|p| p.0.clone());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().pt_2().text_color(t.muted).child("HTTP server"))
            .child(check(
                "fsd-http",
                h.on,
                "Answer over HTTP: its web page, and its API for scripts and other apps",
                |s| s.http.on = !s.http.on,
                cx,
            ))
            .when(h.on, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child("Port")
                        .children(port.map(|f| div().w(px(80.)).child(f)))
                        .child(div().text_xs().text_color(t.muted).child("Enter to save"))
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("fsd-http-address")
                                .cursor_pointer()
                                .text_color(t.accent)
                                .hover(|d| d.underline())
                                .child(address.clone())
                                .on_click(move |_, _, _| {
                                    let _ = ferry_core::platform::open_url(&address);
                                }),
                        ),
                )
                .child(check(
                    "fsd-http-network",
                    h.network,
                    "Let other devices on the network reach it",
                    |s| s.http.network = !s.http.network,
                    cx,
                ))
                .child(check(
                    "fsd-http-token",
                    h.token_for_all,
                    "Ask for the token to search and read files too, not only to change them",
                    |s| s.http.token_for_all = !s.http.token_for_all,
                    cx,
                ))
                .child(div().text_xs().text_color(t.muted).child(
                    match (h.network, h.token_for_all) {
                        (true, false) => {
                            "Anyone on the network can search and read the files it \
                                 indexes. Changing them needs the token, made with fsd \
                                 generate-token."
                        }
                        (true, true) => {
                            "Others on the network reach it at this computer's address, \
                                 with the token (made with fsd generate-token)."
                        }
                        (false, true) => {
                            "Only this computer reaches it, with the token (made with fsd \
                                 generate-token)."
                        }
                        (false, false) => {
                            "Only this computer reaches it. Changing files needs the \
                                 token, made with fsd generate-token."
                        }
                    },
                ))
            })
    }
}

fn about(a: &svc::FsdDaemon) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut line = format!(
        "Ferry Service {}, process {}, running for {}",
        a.version,
        a.pid,
        svc::running_for(a.started_secs, now)
    );
    if a.system_service {
        line.push_str(", for every user");
    }
    line
}

/// On macOS, what Ferry's fsd service needs to search the folders macOS keeps it out of, until it
/// has shown it can look in them.
fn mac_hint(st: &svc::FsdStatus) -> Option<&'static str> {
    if !cfg!(target_os = "macos") || !st.ours {
        return None;
    }
    if st.outdated {
        return Some(
            "This service was installed by an older Ferry Files: it runs fsd where it was built, \
             an older one that may read Desktop, Downloads and the Music library, so macOS asks \
             about them, and again after each build. Install Ferry Service again to update it.",
        );
    }
    // Whether fsd sees them is its answer: no hint before it comes.
    (st.state != "asking" && st.sees_protected != Some(true)).then_some(
        "Ferry Service stays out of Desktop, Documents, Downloads, other apps' data and the Photos and \
         Music libraries until it has Full Disk Access, so macOS doesn't ask about them. To \
         search them: open Full Disk Access, turn on ferry-fsd or drag it in from Finder, then \
         restart Ferry Service.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_full_disk_access_hint_goes_once_fsd_can_look() {
        let mut s = FsdStatus {
            exe: None,
            service: Some("x".into()),
            ours: true,
            config: String::new(),
            state: "ready",
            roots: vec![],
            entries: 0,
            sees_protected: Some(false),
            problem: None,
            outdated: false,
            daemon: None,
            warnings: vec![],
            logs: None,
        };
        let on_mac = cfg!(target_os = "macos");
        assert_eq!(
            mac_hint(&s).is_some_and(|h| h.contains("Full Disk Access")),
            on_mac
        );
        s.outdated = true;
        assert_eq!(
            mac_hint(&s).is_some_and(|h| h.contains("Install Ferry Service again")),
            on_mac
        );
        s.outdated = false;
        s.sees_protected = Some(true);
        assert!(mac_hint(&s).is_none());
        // Nothing while fsd hasn't answered.
        s.sees_protected = Some(false);
        s.state = "asking";
        assert!(mac_hint(&s).is_none());
        s.state = "ready";
        // Another fsd service is left as it is.
        s.sees_protected = None;
        s.ours = false;
        assert!(mac_hint(&s).is_none());
    }
}
