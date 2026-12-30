//! Settings > Search: fsd, the fs project's search daemon, as a service (ferry-core's
//! `fsd_service`): whether it's there and how far its index is, Install and Remove, and the
//! folders it indexes and what it leaves out. Ferry only changes a service it installed.

use super::*;
use crate::editor::{Editor, EditorEvent};
use crate::text_field::{FieldEvent, TextField};
use ferry_core::fsd_service::{self as svc, FsdSettings, FsdStatus};

/// What the Search tab holds.
#[derive(Default)]
pub(super) struct Search {
    /// The code folders.
    #[cfg(feature = "fsd")]
    pub(super) code: super::code::Part,
    status: Option<FsdStatus>,
    settings: Option<FsdSettings>,
    busy: bool,
    pub(super) field: Option<(gpui::Entity<TextField>, gpui::Subscription)>,
    /// The field for a folder to add is shown: + was clicked.
    adding: bool,
    /// What fsd leaves out, a pattern a line, saved with ⌘S or Save.
    skip_box: Option<(gpui::Entity<Editor>, [gpui::Subscription; 2])>,
    /// Where its memory goes, once asked (None inside: it isn't running).
    memory: Option<Result<Option<svc::FsdMemory>, String>>,
    /// The HTTP port, saved with Enter.
    port: Option<(gpui::Entity<TextField>, gpui::Subscription)>,
    /// The token just made, shown till Done: it's kept nowhere.
    new_token: Option<String>,
    /// The user name and password fields of fsd's own user, saved with Enter or Save.
    account: Option<[(gpui::Entity<TextField>, gpui::Subscription); 2]>,
    /// Those fields are shown: Change was clicked, or the box ticked while there's no user.
    changing_account: bool,
    /// The info button is on: the table of how Ferry Service is doing is shown.
    info: bool,
    /// A palette command for this page, done once Ferry Service has answered (`load_search`).
    then: Option<super::SettingsDo>,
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
        if self.search.account.is_none() {
            let field = |hint: &str, masked: bool, cx: &mut Context<Self>| {
                let f = cx.new(|cx| {
                    let mut f = TextField::new("", 0..0, cx);
                    f.set_hint(hint.to_string());
                    if masked { f.masked() } else { f }
                });
                let sub = cx.subscribe(&f, |this, _, ev: &FieldEvent, cx| match ev {
                    FieldEvent::Submit(_) => this.save_account(cx),
                    FieldEvent::Cancel => this.stop_changing_account(cx),
                    FieldEvent::Changed(_) => {}
                });
                (f, sub)
            };
            self.search.account =
                Some([field("User name", false, cx), field("Password", true, cx)]);
        }
        if self.search.info {
            self.load_memory(cx);
        }
        #[cfg(feature = "fsd")]
        self.load_code(cx);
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
                if let Some(d) = this.search.then.take() {
                    this.search_do(d, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The page as it is once Ferry Service has answered, for a test that asks none.
    #[cfg(all(test, feature = "fsd"))]
    pub(crate) fn search_for_test(&mut self, cx: &mut Context<Self>) {
        self.tab = Tab::Search;
        self.search.status = Some(FsdStatus {
            exe: None,
            service: None,
            ours: false,
            config: String::new(),
            state: "off",
            roots: vec![],
            entries: 0,
            problem: None,
            daemon: None,
            warnings: vec![],
            logs: None,
        });
        let none = serde_json::json!({
            "folders": [], "skip": [], "hidden": false, "web_address": "http://127.0.0.1:7700/"
        });
        self.search.settings = serde_json::from_value(none).ok();
        self.load_code(cx);
    }

    pub(super) fn search_known(&self) -> Option<&FsdSettings> {
        self.search.settings.as_ref()
    }

    /// A palette command for this page, done once the page has read Ferry Service's state (in
    /// place of one waiting before). A folder to add is typed in the page's field, shown at once.
    pub(super) fn search_then(
        &mut self,
        d: super::SettingsDo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = match d {
            super::SettingsDo::AddIndexFolder => {
                self.search.adding = true;
                self.search.field.as_ref().map(|(f, _)| f.clone())
            }
            super::SettingsDo::SetAccount => {
                self.search.changing_account = true;
                self.search.account.as_ref().map(|[(f, _), _]| f.clone())
            }
            _ => None,
        };
        if let Some(f) = field {
            window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
        }
        self.search.then = Some(d);
    }

    /// Does a palette command for this page as its control does, or says why it can't.
    fn search_do(&mut self, d: super::SettingsDo, cx: &mut Context<Self>) {
        use super::SettingsDo as D;
        let Some(st) = self.search.status.clone() else {
            return;
        };
        let s = self.search.settings.clone();
        let token = s.as_ref().is_some_and(|s| s.http.token);
        let account = s.as_ref().is_some_and(|s| s.http_user.is_some());
        let can_change = st.service.is_none() || st.ours;
        let say = |this: &mut Self, words: &str, cx: &mut Context<Self>| {
            this.note = Some((words.to_string(), true));
            cx.notify();
        };
        if self.search.busy && matches!(d, D::Service(_) | D::Tidy) {
            return say(self, "Ferry Service is busy. Try again when it's done.", cx);
        }
        let not_ours = "This Ferry Service wasn't installed by Ferry, so Ferry leaves it as it is.";
        match d {
            D::Service("install") if !can_change => say(self, not_ours, cx),
            D::Service("restart" | "remove") if !st.ours => say(
                self,
                "Ferry hasn't installed Ferry Service on this computer.",
                cx,
            ),
            D::Service("reindex") | D::Tidy | D::FsdInfo if st.daemon.is_none() => say(
                self,
                "Ferry Service isn't running. Start it, then try again.",
                cx,
            ),
            D::Service(what) => self.service(what, cx),
            D::Tidy => self.tidy_now(cx),
            D::FsdInfo => {
                if !self.search.info {
                    self.search.info = true;
                    self.search.memory = None;
                    self.load_memory(cx);
                }
            }
            D::FsdLogs => match st.logs {
                Some(logs) => cx.emit(SettingsEvent::ShowFolder(logs)),
                None => say(self, "Ferry Service has no logs on this computer yet.", cx),
            },
            D::FsdAllow => self.allow_fsd(cx),
            D::FsdAsk | D::AddIndexFolder | D::SetAccount => {}
            _ if !can_change => say(self, not_ours, cx),
            _ if s.is_none() => say(
                self,
                "Ferry Service's settings couldn't be read, so they can't be changed.",
                cx,
            ),
            D::FsdFlag(id) => self.change(super::commands::fsd_flag(id).flip, cx),
            D::AddLists => self.add_lists(cx),
            D::ServeFolder => self.serve_folder(cx),
            D::StopServing => match s.and_then(|s| s.web_dir) {
                Some(_) => self.change(|s| s.web_dir = None, cx),
                None => say(
                    self,
                    "Ferry Service isn't serving a folder of web pages.",
                    cx,
                ),
            },
            D::OpenWebPage => match s.filter(|s| s.http.on) {
                Some(s) => cx.open_url(&s.web_address),
                None => say(
                    self,
                    "Ferry Service doesn't answer over HTTP. Turn on “Answer over HTTP” first.",
                    cx,
                ),
            },
            D::NewToken if token => self.ask_token(true, cx),
            D::NewToken => self.change_token(true, cx),
            D::RemoveToken if token => self.ask_token(false, cx),
            D::RemoveToken => say(self, "Ferry Service has no token to remove.", cx),
            D::RemoveAccount if account => self.ask_remove_account(cx),
            D::RemoveAccount => say(
                self,
                "Ferry Service has no user name and password of its own.",
                cx,
            ),
            _ => {}
        }
    }

    /// One of Ferry Service's choices that are on or off (`commands::FSD_FLAGS`), as a box and
    /// its words.
    fn fsd_check(
        &self,
        id: &'static str,
        s: &FsdSettings,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = theme(cx);
        let f = super::commands::fsd_flag(id);
        div()
            .id(f.id)
            .check_named(f.words, (f.on)(s))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .py_1()
            .cursor_pointer()
            .child(crate::widgets::check_box((f.on)(s), t))
            .child(f.words)
            .on_click(cx.listener(move |this, _, _, cx| this.change(f.flip, cx)))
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
        line("Service", service_words(st));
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
            if !a.extensions.is_empty() {
                line("Extensions", a.extensions.join(", "));
            }
        }
        let mut link = |label, id: &'static str, path: &str, file: bool, cx: &mut Context<Self>| {
            rows.push((label, self.path_link(id, path, file, cx).into_any_element()));
        };
        // The settings file of the fsd answering; with none answering, Ferry's, which it would start
        // with.
        let config = st
            .daemon
            .as_ref()
            .map(|a| a.config.as_str())
            .filter(|c| !c.is_empty())
            .unwrap_or(&st.config);
        link("Settings", "fsd-info-config", config, true, cx);
        if let Some(l) = &st.logs {
            link("Logs", "fsd-info-logs", l, false, cx);
        }
        match &st.exe {
            Some(e) => link("Program", "fsd-info-exe", e, true, cx),
            None => rows.push((
                "Program",
                div()
                    .text_color(t.warn)
                    .child("Not on this computer")
                    .into_any_element(),
            )),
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
                "It's installed again from this copy of Ferry and restarts. Its settings and index stay.",
                "Reinstall",
                Icon::Plug,
            ),
            "install" => (
                "Install Ferry Service?",
                "It runs in the background as a service and indexes the folders below, so searches find files at once.",
                "Install",
                Icon::Plug,
            ),
            "remove" => (
                "Remove Ferry Service?",
                "It stops and isn't started again. Its settings and index stay, for installing it again.",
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
                        let starting = matches!(what, "install" | "restart") && s.daemon.is_none();
                        this.search.status = Some(s);
                        if starting {
                            this.wait_for_fsd(cx);
                        }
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

    /// Asks a starting fsd each second until it answers, for up to 20 s: only it knows whether
    /// it has Full Disk Access.
    fn wait_for_fsd(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for _ in 0..20 {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let status = cx
                    .background_executor()
                    .spawn(async { svc::status() })
                    .await;
                let answered = status.daemon.is_some();
                let shown = this.update(cx, |this, cx| {
                    if answered && !this.search.busy {
                        this.search.status = Some(status);
                        cx.notify();
                    }
                });
                if answered || shown.is_err() {
                    return;
                }
            }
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
        let b = cx.new(|cx| Editor::text_box(text, None, cx));
        let sub = cx.subscribe(&b, |this, b, ev: &EditorEvent, cx| {
            if let EditorEvent::Save = ev {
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

    /// Makes a token, or takes it away (`make` false), and shows a new one to copy.
    fn change_token(&mut self, make: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    if make {
                        svc::new_token().map(|(token, saved)| (Some(token), saved))
                    } else {
                        svc::remove_token().map(|saved| (None, saved))
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok((token, saved)) => {
                        this.search.new_token = token;
                        this.search.settings = Some(saved.settings);
                        this.note = Some((saved.note, false));
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves the user name and password typed as fsd's own user, in place of the one there was.
    fn save_account(&mut self, cx: &mut Context<Self>) {
        let Some([(user, _), (password, _)]) = &self.search.account else {
            return;
        };
        let (user, password) = (user.clone(), password.clone());
        let (name, secret) = (
            user.read(cx).text().to_string(),
            password.read(cx).text().to_string(),
        );
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { svc::set_account(&name, &secret) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(saved) => {
                        this.search.settings = Some(saved.settings);
                        this.note = Some((saved.note, false));
                        this.stop_changing_account(cx);
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Empties the user name and password fields and hides them over the user there is.
    fn stop_changing_account(&mut self, cx: &mut Context<Self>) {
        if let Some(fields) = &self.search.account {
            for (f, _) in fields {
                f.update(cx, |f, cx| f.set_text("", cx));
            }
        }
        self.search.changing_account = false;
        cx.notify();
    }

    /// Asks before fsd's own user goes: what signs in with it can't any more.
    fn ask_remove_account(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            "Remove the user name and password?",
            "Scripts, browsers and devices that sign in with them can't any more.",
            "Remove",
            move |_, cx| {
                let _ = me.update(cx, |_, cx| {
                    cx.spawn(async move |this, cx| {
                        let done = cx
                            .background_executor()
                            .spawn(async { svc::remove_account() })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            match done {
                                Ok(saved) => {
                                    this.search.settings = Some(saved.settings);
                                    this.note = Some((saved.note, false));
                                    this.stop_changing_account(cx);
                                }
                                Err(e) => this.note = Some((e, true)),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                });
            },
        )
        .danger()
        .show(cx);
    }

    /// Asks before a token that may be in use goes, replaced by a new one (`make`) or not.
    fn ask_token(&mut self, make: bool, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let (title, yes) = if make {
            ("Replace the token?", "Replace")
        } else {
            ("Remove the token?", "Remove")
        };
        crate::ask::Ask::new(
            title,
            "Scripts and devices that sign in with the one there is now can't any more.",
            yes,
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.change_token(make, cx));
            },
        )
        .danger()
        .show(cx);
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
        let can_change = st.service.is_none() || st.ours;
        div()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().child(state_words(st)))
            .when(st.exe.is_none(), |d| {
                d.child(
                    div()
                        .text_color(t.warn)
                        .child("The Ferry Service program isn't on this computer."),
                )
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
                    .child(crate::widgets::icon_toggle(
                        "fsd-info",
                        Icon::Info,
                        if self.search.info {
                            "Hide how Ferry Service is doing"
                        } else {
                            "How Ferry Service is doing: its files, memory, process and program"
                        },
                        self.search.info,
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
            .when_some(disk_access(st), |d, need| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(t.warn)
                                .child(need.words(st)),
                        )
                        .child(match need {
                            DiskAccess::Ask => word_button(
                                "fsd-allow",
                                Some(Icon::Lock),
                                "Open Full Disk Access",
                                false,
                                t,
                                cx.listener(|this, _, _, cx| this.allow_fsd(cx)),
                            )
.into_any_element(),
                            DiskAccess::Restart => word_button(
                                "fsd-allowed",
                                Some(Icon::Restore),
                                "Restart Ferry Service",
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    if !this.search.busy {
                                        this.service("restart", cx)
                                    }
                                }),
                            )
.into_any_element(),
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
                                            window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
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
                                    .hover(|s| s.bg(t.hover))
                                    .when(i + 1 < rows, |d| d.border_b_1().border_color(t.line))
                                    .child(
                                        self.path_link(("fsd-folder-path", i), f, false, cx)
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
                                .px_1()
                                .hover(|s| s.bg(t.hover))
                                .child(
                                    self.path_link(("fsd-list-path", i), f, true, cx)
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
                        .child(self.http_part(&s, cx))
                        .child(self.fsd_check("fsd-hidden", &s, cx))
                        .child(self.fsd_check("fsd-text", &s, cx))
                        .map(|d| {
                            #[cfg(feature = "fsd")]
                            let d = d.children(self.code_part(cx));
                            d
                        })
                        .child(self.fsd_check("fsd-tidy", &s, cx))
                        .child(self.fsd_check("fsd-disks", &s, cx))
                        .child(self.fsd_check("fsd-new-disks", &s, cx))
                        .when(super::commands::has_use("fsd-unplugged"), |d| {
                            d.child(self.fsd_check("fsd-unplugged", &s, cx))
                        })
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
                                                move |_, _, cx| {
                                                    saver.update(cx, |_, cx| cx.emit(EditorEvent::Save))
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

impl SettingsView {
    /// fsd's HTTP server: on or off, and under it, indented, its port and address, who can
    /// reach it, whether it hands out files, its own web pages and how callers sign in.
    fn http_part(&self, s: &FsdSettings, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let h = s.http;
        let heading = |words: &'static str| div().pt_2().text_color(t.muted).child(words);
        let address = s.web_address.clone();
        let port = self.search.port.as_ref().map(|p| p.0.clone());
        let inner = div()
            .pl_6()
            .flex()
            .flex_col()
            .gap_1()
            .child(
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
                            .named(gpui::Role::Link, address.clone())
                            .reached()
                            .cursor_pointer()
                            .text_color(t.accent)
                            .hover(|d| d.underline())
                            .child(address.clone())
                            .on_click(move |_, _, cx| {
                                cx.open_url(&address);
                            }),
                    ),
            )
            .child(self.fsd_check("fsd-http-network", s, cx))
            .child(self.fsd_check("fsd-http-downloads", s, cx))
            .child(div().text_xs().text_color(t.muted).child(if h.downloads {
                "Callers who may read files can download them and see them in previews."
            } else {
                "Callers search, list folders and see thumbnails, but can't download files or \
                 preview them."
            }))
            .child(self.web_pages(s, cx))
            .child(heading("Ways to sign in"))
            .child(self.fsd_check("fsd-http-login", s, cx))
            .child(self.token_row(h.token, cx))
            .children(self.new_token_box(cx))
            .child(self.account_row(s.http_user.as_deref(), cx))
            .child(self.fsd_check("fsd-http-all", s, cx))
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .child(http_words(&h, s.http_user.is_some())),
            );
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(heading("HTTP server"))
            .child(self.fsd_check("fsd-http", s, cx))
            .child(
                div()
                    .pl_6()
                    .text_xs()
                    .text_color(t.muted)
                    .child("Its web page, and its API for scripts and other apps."),
            )
            .when(h.on, |d| d.child(inner))
    }

    /// The web pages Ferry Service serves in place of its own: a folder of the user's, or none.
    fn web_pages(&self, s: &FsdSettings, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .pt_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_color(t.muted).child("Custom web pages"))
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
                "Ferry Service serves the folder's index.html and the files beside it at its HTTP \
                 address, without signing in: put nothing there you wouldn't show anyone who can \
                 reach it.",
            ))
            .children(s.web_dir.as_ref().map(|dir| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .hover(|s| s.bg(t.hover))
                    .child(self.path_link("fsd-web-path", dir, false, cx).flex_1())
                    .child(icon_button(
                        "fsd-web-stop",
                        Icon::Close,
                        "Stop serving this folder: its own web page comes back",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.change(|s| s.web_dir = None, cx)),
                    ))
            }))
    }

    /// fsd's own user name and password as a way to sign in: a box ticked while there's one
    /// (ticking shows the fields to set it, unticking removes it), and Change.
    fn account_row(&self, user: Option<&str>, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let adding = user.is_none() && self.search.changing_account;
        let has = user.is_some();
        let row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .py_1()
            .child(
                div()
                    .id("fsd-account")
                    .check_named("A user name and password of its own", has || adding)
                    .flex_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(crate::widgets::check_box(has || adding, t))
                    .child(match user {
                        Some(u) => format!("A user name and password of its own: {u}"),
                        None => "A user name and password of its own".to_string(),
                    })
                    // On: type them; off: removed, once asked (or, not saved yet, put away).
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if has {
                            this.ask_remove_account(cx);
                        } else if adding {
                            this.stop_changing_account(cx);
                        } else {
                            this.search.changing_account = true;
                            if let Some([(f, _), _]) = &this.search.account {
                                window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
                            }
                            cx.notify();
                        }
                    })),
            )
            .when(user.is_some() && !self.search.changing_account, |d| {
                d.child(word_button(
                    "fsd-account-change",
                    None,
                    "Change…",
                    false,
                    t,
                    cx.listener(|this, _, window, cx| {
                        this.search.changing_account = true;
                        if let Some([(f, _), _]) = &this.search.account {
                            window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
                        }
                        cx.notify();
                    }),
                ))
            });
        let fields = self
            .search
            .account
            .as_ref()
            .filter(|_| self.search.changing_account)
            .map(|[(name, _), (password, _)]| {
                crate::text_field::tab_between(
                    div()
                        .pl_6()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(160.)).child(name.clone()))
                        .child(div().w(px(160.)).child(password.clone()))
                        .child(word_button(
                            "fsd-account-save",
                            None,
                            "Save",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.save_account(cx)),
                        ))
                        .when(has, |d| {
                            d.child(word_button(
                                "fsd-account-cancel",
                                None,
                                "Cancel",
                                false,
                                t,
                                cx.listener(|this, _, _, cx| this.stop_changing_account(cx)),
                            ))
                        }),
                    vec![name.clone(), password.clone()],
                )
            });
        div().flex().flex_col().child(row).children(fields).child(
            div().pl_6().text_xs().text_color(t.muted).child(
                "For browsers and apps that ask for a user name and password, from any device \
                 that reaches it. Only the password's hash is kept.",
            ),
        )
    }

    /// The token as a way to sign in: a box ticked while there's one (ticking makes one, unticking
    /// removes it), and Replace.
    fn token_row(&self, set: bool, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .py_1()
            .child(
                div()
                    .id("fsd-token")
                    .check_named("A token, for scripts and other devices", set)
                    .flex_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(crate::widgets::check_box(set, t))
                    .child("A token, for scripts and other devices")
                    // On: one is made and shown; off: removed, once asked.
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if set {
                            this.ask_token(false, cx)
                        } else {
                            this.change_token(true, cx)
                        }
                    })),
            )
            .when(set, |d| {
                d.child(word_button(
                    "fsd-token-replace",
                    None,
                    "Replace…",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| this.ask_token(true, cx)),
                ))
            })
    }

    /// The token just made, to copy while it can be seen.
    fn new_token_box(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let token = self.search.new_token.clone()?;
        let t = theme(cx);
        let copied = token.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .border_1()
                .border_color(t.line)
                .rounded(crate::theme::size::r8())
                .child("The new token. Copy it now: it isn't shown again.")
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
                                .text_xs()
                                .font_family(crate::theme::code_font(cx))
                                .child(token),
                        )
                        .child(word_button(
                            "fsd-token-copy",
                            Some(Icon::Copy),
                            "Copy",
                            true,
                            t,
                            move |_, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    copied.clone(),
                                ))
                            },
                        ))
                        .child(word_button(
                            "fsd-token-done",
                            None,
                            "Done",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.search.new_token = None;
                                cx.notify();
                            }),
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .child("Scripts send it as: Authorization: Bearer, then the token."),
                ),
        )
    }
}

/// What the HTTP settings come to: who can do what, and what's missing for it. `account`: fsd
/// has a user name and password of its own.
fn http_words(h: &svc::FsdHttp, account: bool) -> String {
    let who = if h.network {
        "Anyone on the network"
    } else {
        "Anyone using this computer"
    };
    let mut words = match (h.sign_in_for_all, h.os_login || h.token || account) {
        (true, false) => {
            return "No way to sign in is set up, so it refuses everything. Turn one on above."
                .into();
        }
        (false, false) => format!(
            "{who} can search and read the files it indexes. Nobody can change them until a way \
             to sign in is set up."
        ),
        (false, true) => format!(
            "{who} can search and read the files it indexes. Changing them needs signing in."
        ),
        (true, true) if h.network => {
            "Others on the network reach it at this computer's address, and have to sign in.".into()
        }
        (true, true) => "Only this computer reaches it, and has to sign in.".into(),
    };
    if h.network {
        words += match (h.token, account) {
            (false, false) => " Other devices can sign in only with a token or its own password.",
            (true, false) => {
                " The token isn't encrypted on the way: use it only on a network you trust."
            }
            (false, true) => {
                " The password isn't encrypted on the way: use it only on a network you trust."
            }
            (true, true) => {
                " The token and password aren't encrypted on the way: use them only on a network \
                 you trust."
            }
        };
    }
    words
}

/// On macOS, what Ferry's fsd service needs to search the folders macOS keeps it out of, until it
/// has shown it can look in them.
fn state_words(st: &FsdStatus) -> String {
    let state = match st.state {
        "ready" => "Running, index complete",
        "indexing" => "Running, indexing",
        "off" => "Not running",
        "asking" => "Asking…",
        _ => "Unknown: this build can't ask it",
    };
    format!("Ferry Service: {state}")
}

fn service_words(st: &FsdStatus) -> String {
    match (&st.service, st.ours) {
        (None, _) => "Not installed".to_string(),
        (Some(p), true) => format!("Installed ({p})"),
        (Some(p), false) => format!(
            "Installed with its own settings ({p}): Ferry searches with it and leaves it as \
             it is"
        ),
    }
}

/// What Ferry's service needs before it can index the folders macOS keeps it out of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DiskAccess {
    /// Full Disk Access, which only the user can give.
    Ask,
    /// A restart: it has been given access since it started.
    Restart,
}

/// As the fsd answering says; None before it answers, and for another fsd's service, which is
/// left as it is.
fn disk_access(st: &FsdStatus) -> Option<DiskAccess> {
    let d = st.daemon.as_ref().filter(|_| st.ours)?;
    match d.full_disk_access {
        _ if d.kept_out.is_empty() => None,
        Some(true) => Some(DiskAccess::Restart),
        // Not known counts as no: fsd stays out of the folders then too.
        _ => Some(DiskAccess::Ask),
    }
}

impl DiskAccess {
    fn words(self, st: &FsdStatus) -> String {
        let folders = st.daemon.iter().flat_map(|d| &d.kept_out);
        let names: Vec<&str> = folders.map(|p| p.rsplit('/').next().unwrap_or(p)).collect();
        let names = match names.len() {
            0..=4 => names.join(", "),
            n => format!("{} and {} more", names[..3].join(", "), n - 3),
        };
        match self {
            Self::Ask => format!(
                "Ferry Service doesn't have Full Disk Access, so searches leave out {names}. Open \
                 Full Disk Access, turn on ferry-fsd or drag it in from Finder, then restart Ferry \
                 Service."
            ),
            Self::Restart => {
                format!("Ferry Service has Full Disk Access now. Restart it to index {names}.")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_http_settings_say_who_can_sign_in() {
        let words = |network, sign_in_for_all, os_login, token, account| {
            http_words(
                &svc::FsdHttp {
                    network,
                    sign_in_for_all,
                    os_login,
                    token,
                    ..Default::default()
                },
                account,
            )
        };
        let h = |network, sign_in_for_all, os_login, token| {
            words(network, sign_in_for_all, os_login, token, false)
        };
        assert!(h(true, true, false, false).contains("refuses everything"));
        assert!(h(false, false, false, false).contains("Nobody can change them"));
        // This computer's passwords aren't taken from another device; fsd's own one is.
        assert!(h(true, true, true, false).contains("only with a token or its own password"));
        assert!(h(true, true, false, true).contains("isn't encrypted"));
        assert!(words(true, true, false, false, true).contains("password isn't encrypted"));
        assert!(!words(false, true, false, false, true).contains("refuses everything"));
        assert_eq!(
            h(false, true, true, false),
            "Only this computer reaches it, and has to sign in."
        );
    }

    #[test]
    fn full_disk_access_is_asked_for_as_fsd_says() {
        let mut s = FsdStatus {
            exe: None,
            service: Some("x".into()),
            ours: true,
            config: String::new(),
            state: "ready",
            roots: vec![],
            entries: 0,
            problem: None,
            daemon: None,
            warnings: vec![],
            logs: None,
        };
        assert_eq!(disk_access(&s), None, "nothing before fsd answers");
        let mut says = |access, kept_out: &[&str], ours| {
            s.ours = ours;
            s.daemon = Some(svc::FsdDaemon {
                full_disk_access: access,
                kept_out: kept_out.iter().map(|p| p.to_string()).collect(),
                ..Default::default()
            });
            disk_access(&s).map(|n| (n, n.words(&s)))
        };
        let out = ["/Users/me/Desktop", "/Users/me/Library/Containers"];
        let (need, words) = says(Some(false), &out, true).unwrap();
        assert_eq!(need, DiskAccess::Ask);
        assert!(words.contains("leave out Desktop, Containers."));
        let (need, words) = says(Some(true), &out, true).unwrap();
        assert_eq!(need, DiskAccess::Restart);
        assert!(words.contains("Restart it to index Desktop, Containers."));
        assert_eq!(says(Some(true), &[], true), None);
        // It indexes none of those folders.
        assert_eq!(says(Some(false), &[], true), None);
        assert_eq!(says(None, &[], true), None);
        assert_eq!(says(None, &out, true).unwrap().0, DiskAccess::Ask);
        let many = [
            "/a/Desktop",
            "/a/Documents",
            "/a/Downloads",
            "/a/Music",
            "/a/TV",
        ];
        let (_, words) = says(Some(false), &many, true).unwrap();
        assert!(words.contains("leave out Desktop, Documents, Downloads and 2 more."));
        assert_eq!(says(Some(false), &out, false), None);
    }
}
