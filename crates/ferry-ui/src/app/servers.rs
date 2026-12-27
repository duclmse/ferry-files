//! Server connections: connecting, the form, saving and removing them.

use super::*;

/// What's done with a server once it's connected.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Then {
    /// Nothing: it's in the sidebar.
    Stay,
    /// It opens in the active pane.
    Show,
    /// It opens with the filter box, to search all of it.
    Search,
}

impl Ferry {
    /// The addresses of the shares in the list, as `smb::mounts` takes them.
    pub(super) fn share_addrs(&self) -> Vec<String> {
        self.servers
            .iter()
            .filter(|c| c.kind.mounted())
            .map(Conn::addr)
            .collect()
    }

    /// The device connection `c` is connected as, when it is.
    pub(super) fn server_info(&self, c: &Conn) -> Option<&Info> {
        self.conns.iter().find(|i| c.is(i))
    }

    /// Where share `c` is mounted, when it is.
    pub(super) fn mount_of(&self, c: &Conn) -> Option<&SmbMount> {
        let addr = c.addr();
        self.mounts.iter().find(|m| m.share == addr)
    }

    /// Whether `c` is connected right now (a session, or its share mounted).
    pub(super) fn server_connected(&self, c: &Conn) -> bool {
        self.server_info(c).is_some() || self.mount_of(c).is_some()
    }

    /// Connects `c` (mounts a share) in the background; then does `then` with it.
    pub(super) fn connect_server(&mut self, c: Conn, then: Then, cx: &mut Context<Self>) {
        self.server_state.insert(c.id.clone(), Server::Connecting);
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            let c2 = c.clone();
            let got = cx
                .background_executor()
                .spawn(async move { conns::connect(&st2, &c2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.server_state.remove(&c.id);
                // Taken out of the list while connecting.
                let kept = this.servers.iter().any(|x| x.id == c.id);
                match got {
                    Ok(Connected::Device(info)) => {
                        if !kept {
                            st.close(&[info.id]);
                            return;
                        }
                        this.conns = connect::connections(&st);
                        this.web_follow(&info.id, cx);
                        match then {
                            Then::Stay => {}
                            Then::Show => this.go_device(&info.id, info.default_dir.clone(), cx),
                            Then::Search => this.search_all_of(&info.id, c.title(), cx),
                        }
                    }
                    Ok(Connected::Mounted(m)) => {
                        this.mounts.retain(|x| x.path != m.path);
                        this.mounts.push(m.clone());
                        if then != Then::Stay {
                            let pane = this.files_pane(cx);
                            pane.update(cx, |p, cx| p.open_place("pc", m.path.clone(), cx));
                        }
                    }
                    // Connected meanwhile.
                    Err(e) if e.contains("already added") => {}
                    Err(e) => {
                        this.server_state.insert(c.id.clone(), Server::Failed(e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Searches all of `c`, an Everything or fsd server, connecting it first when it isn't.
    pub(super) fn search_server(&mut self, c: Conn, cx: &mut Context<Self>) {
        match self.server_info(&c).map(|i| i.id.clone()) {
            Some(src) => self.search_all_of(&src, c.title(), cx),
            None if matches!(self.server_state.get(&c.id), Some(Server::Connecting)) => {}
            None => self.connect_server(c, Then::Search, cx),
        }
    }

    /// Shows the top of server `src` with the filter box open, to search all of it.
    fn search_all_of(&mut self, src: &str, name: String, cx: &mut Context<Self>) {
        // Settings or another panel lies over the tabs.
        self.panel = None;
        let pane = self.list_pane(src, cx);
        let handle = self.window;
        // After a new tab has taken the keyboard, so the box has it.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                pane.update(cx, |p, cx| p.search_all(&name, window, cx))
            });
        });
    }

    /// Opens the form for a new connection (from `address`, when one was typed), or for
    /// changing connection `id`.
    pub(super) fn open_form(
        &mut self,
        id: Option<String>,
        address: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conn = id
            .as_ref()
            .and_then(|id| self.servers.iter().find(|c| c.id == *id).cloned());
        let is_new = conn.is_none();
        let conn = conn.unwrap_or_else(|| match address {
            Some(a) => Conn::from_address(&a),
            None => Conn::new(conns::ConnKind::Fsd),
        });
        let form = cx.new(|cx| ServerForm::new(conn, is_new, window, cx));
        let sub = cx.subscribe(&form, |this, form, ev: &FormEvent, cx| match ev {
            FormEvent::Cancel => {
                this.form = None;
                cx.notify();
            }
            FormEvent::Save {
                conn,
                password,
                place,
            } => this.save_server(form, (**conn).clone(), (password.clone(), *place), cx),
            FormEvent::Test { conn, password } => {
                let (st, c, pw) = (this.st.clone(), (**conn).clone(), password.clone());
                cx.spawn(async move |_, cx| {
                    let got = cx
                        .background_executor()
                        .spawn(async move { conns::test(&st, &c, &pw) })
                        .await;
                    form.update(cx, |f, cx| f.tested(got, cx));
                })
                .detach();
            }
        });
        self.form = Some((form, id, sub));
        cx.notify();
    }

    /// Keeps `c` (new or changed), with `password` saved in `place` when one was typed (else the
    /// one saved before moved there), and
    /// connects it.
    pub(super) fn save_server(
        &mut self,
        form: Entity<ServerForm>,
        mut c: Conn,
        (password, place): (String, secrets::Place),
        cx: &mut Context<Self>,
    ) {
        if self
            .servers
            .iter()
            .any(|x| x.id != c.id && x.kind == c.kind && x.addr() == c.addr())
        {
            form.update(cx, |f, cx| {
                f.fail("That connection is already in the list.".into(), cx)
            });
            return;
        }
        let old = self.servers.iter().find(|x| x.id == c.id).cloned();
        let (id, auth, saved) = (c.id.clone(), c.auth, c.saved);
        cx.spawn(async move |this, cx| {
            let pw = password;
            // The password: a new one saved, or the saved one forgotten when it's no longer used.
            let kept = cx
                .background_executor()
                .spawn(async move {
                    if !pw.is_empty() && auth != conns::Auth::System {
                        secrets::set(&id, &pw, place).map(|_| Some(true))
                    } else if auth == conns::Auth::System && saved {
                        secrets::clear(&id).map(|_| Some(false))
                    } else if saved {
                        secrets::move_to(&id, place).map(|_| None)
                    } else {
                        Ok(None)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match kept {
                    Ok(Some(s)) => c.saved = s,
                    Ok(None) => {}
                    Err(e) => {
                        form.update(cx, |f, cx| f.fail(e, cx));
                        return;
                    }
                }
                // A server connected with the old settings is disconnected first.
                if let Some(old) = &old
                    && let Some(info) = this.server_info(old)
                {
                    let id = info.id.clone();
                    this.disconnect(id, cx);
                }
                match this.servers.iter_mut().find(|x| x.id == c.id) {
                    Some(x) => *x = c.clone(),
                    None => this.servers.push(c.clone()),
                }
                if let Err(e) = conns::save(&conns::file(), &this.servers) {
                    this.note = Some((e, true));
                }
                this.form = None;
                // Where its password goes is where the next new one's starts.
                this.remember(cx);
                this.connect_server(c, Then::Show, cx);
            });
        })
        .detach();
    }

    /// The connections as Settings > Connections lists them, each with how it is.
    pub(super) fn server_rows(&self) -> Vec<ServerRow> {
        self.servers
            .iter()
            .map(|c| {
                let (on, status, bad) = if self.server_info(c).is_some() {
                    (true, "Connected".to_string(), false)
                } else if let Some(m) = self.mount_of(c) {
                    let at = ferry_core::platform::native(&m.path).display().to_string();
                    (true, format!("Connected at {at}"), false)
                } else {
                    match self.server_state.get(&c.id) {
                        Some(Server::Connecting) => (false, "Connecting…".to_string(), false),
                        Some(Server::Failed(e)) => (false, e.clone(), true),
                        None => (
                            false,
                            "Not connected. Click it in the sidebar to connect.".to_string(),
                            false,
                        ),
                    }
                };
                ServerRow {
                    conn: c.clone(),
                    on,
                    status,
                    bad,
                }
            })
            .collect()
    }

    /// Asks before taking connection `id` out of the list: its saved password goes with it.
    pub(super) fn remove_server(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.servers.iter().find(|x| x.id == id) else {
            return;
        };
        let body = if c.saved {
            "Its saved password is deleted too. A mounted share stays mounted."
        } else {
            "A mounted share stays mounted."
        };
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            format!("Remove {} from the connections?", c.title()),
            body,
            "Remove",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.remove_server_now(id.clone(), cx));
            },
        )
        .icon(Icon::Trash)
        .show(cx);
    }

    /// Takes connection `id` out of the list: disconnects it and forgets its password. A mounted
    /// share stays mounted until it's unmounted.
    fn remove_server_now(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.servers.iter().find(|x| x.id == id).cloned() else {
            return;
        };
        self.servers.retain(|x| x.id != id);
        self.server_state.remove(&id);
        let fold = format!("srv:{id}");
        if crate::settings::prefs_ref(cx).side_folded.contains(&fold) {
            let mut p = prefs(cx);
            p.side_folded.remove(&fold);
            cx.set_global(p);
            self.remember(cx);
        }
        if let Err(e) = conns::save(&conns::file(), &self.servers) {
            self.note = Some((e, true));
        }
        if let Some(info) = self.server_info(&c) {
            let dev = info.id.clone();
            self.disconnect(dev, cx);
        }
        if c.saved {
            cx.background_executor()
                .spawn(async move {
                    let _ = secrets::clear(&id);
                })
                .detach();
        }
        cx.notify();
    }
}
