//! Connecting to a database (the Tauri app's Databases view's connection form): each driver's
//! form (SQLite, Postgres, the extension drivers that are on), the password kept in the system's
//! keychain, an optional SSH server to go through, the connections used before, and turning the
//! extension drivers in the app's folder on and off. ferry-core's `db::connect` does the work.

use super::*;
use crate::widgets::check_box;
use ferry_core::db::{ext, DriverInfo, Ssh};
use std::collections::HashMap;

/// A connection kept to use again: the driver, its fields (no password: that's in the keychain
/// under `secret`), and an SSH server to go through.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Saved {
    pub driver: String,
    pub fields: Vec<(String, String)>,
    #[serde(default)]
    pub ssh: String,
    pub secret: String,
}

impl Saved {
    pub fn title(&self) -> String {
        let get = |k: &str| {
            self.fields
                .iter()
                .find(|f| f.0 == k)
                .map_or("", |f| f.1.as_str())
        };
        let what = [get("database"), get("host"), get("file"), get("path")]
            .into_iter()
            .find(|v| !v.is_empty())
            .or_else(|| {
                self.fields
                    .iter()
                    .map(|f| f.1.as_str())
                    .find(|v| !v.is_empty())
            })
            .unwrap_or("");
        format!("{} · {what}", self.driver)
    }
}

pub enum ConnectEvent {
    Close,
    /// Connected: show it in the active pane.
    Opened {
        session: Arc<dyn Session>,
        allow: bool,
        title: String,
    },
    /// The connections kept changed.
    Kept(Vec<Saved>),
}

pub struct ConnectView {
    mac: Arc<Device>,
    drivers: Vec<DriverInfo>,
    driver: usize,
    /// Each field: key, kind, label, and where it's typed.
    fields: Vec<(String, String, String, Entity<TextField>)>,
    ssh: Entity<TextField>,
    allow: bool,
    saved: Vec<Saved>,
    exts: Vec<ext::DbExt>,
    note: Option<(String, bool)>,
    busy: bool,
}

impl EventEmitter<ConnectEvent> for ConnectView {}

impl ConnectView {
    pub fn new(mac: Arc<Device>, saved: Vec<Saved>, cx: &mut Context<Self>) -> Self {
        let ssh = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Through an SSH server (user@host), if it isn't reachable directly");
            f
        });
        let mut this = ConnectView {
            mac,
            drivers: vec![],
            driver: 0,
            fields: vec![],
            ssh,
            allow: false,
            saved,
            exts: vec![],
            note: None,
            busy: false,
        };
        this.load(cx);
        this
    }

    /// The drivers and extensions, in the background: extensions are asked their forms.
    fn load(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (infos, exts) = cx
                .background_executor()
                .spawn(async {
                    let infos: Vec<DriverInfo> = db::drivers()
                        .into_iter()
                        .chain(ext::drivers())
                        .map(|d| d.info())
                        .collect();
                    (infos, ext::list())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.drivers = infos;
                this.exts = exts;
                // Postgres first when there: SQLite files open from the pane.
                let at = this
                    .drivers
                    .iter()
                    .position(|d| d.name != "sqlite")
                    .unwrap_or(0);
                this.pick(at, None, cx);
            });
        })
        .detach();
    }

    fn pick(&mut self, i: usize, from: Option<&Saved>, cx: &mut Context<Self>) {
        let Some(d) = self.drivers.get(i).cloned() else {
            return;
        };
        self.driver = i;
        self.fields = d
            .fields
            .iter()
            .map(|f| {
                let start = from
                    .and_then(|s| s.fields.iter().find(|x| x.0 == f.key))
                    .map_or(f.default.clone(), |x| x.1.clone());
                let secret = f.kind == "secret";
                let hint = if f.choices.is_empty() {
                    f.label.clone()
                } else {
                    format!(
                        "{} ({})",
                        f.label,
                        f.choices
                            .iter()
                            .map(|c| c.0.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                let field = cx.new(|cx| {
                    let mut t = TextField::new(&start, start.len()..start.len(), cx);
                    t.set_hint(hint);
                    if secret {
                        t.masked()
                    } else {
                        t
                    }
                });
                (f.key.clone(), f.kind.clone(), f.label.clone(), field)
            })
            .collect();
        if let Some(s) = from {
            let ssh = s.ssh.clone();
            self.ssh.update(cx, |f, cx| f.set_text(&ssh, cx));
        }
        cx.notify();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.drivers.get(self.driver).cloned() else {
            return;
        };
        if self.busy {
            return;
        }
        let mut fields: HashMap<String, String> = HashMap::new();
        let mut password = None;
        for (k, kind, _, f) in &self.fields {
            let v = f.read(cx).text().to_string();
            if kind == "secret" {
                password = Some(v);
            } else {
                fields.insert(k.clone(), v);
            }
        }
        let ssh_server = self.ssh.read(cx).text().trim().to_string();
        let mut kept: Vec<(String, String)> =
            fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        kept.sort();
        let secret_id = format!(
            "db:{}:{}",
            info.name,
            kept.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(";")
        );
        let saved = Saved {
            driver: info.name.clone(),
            fields: kept,
            ssh: ssh_server.clone(),
            secret: secret_id.clone(),
        };
        let allow = self.allow;
        self.busy = true;
        self.note = Some(("Connecting…".into(), false));
        cx.notify();
        let title = saved.title();
        let mac = self.mac.clone();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    // The password goes to the keychain; the driver reads it from there.
                    if let Some(p) = password.filter(|p| !p.is_empty()) {
                        ferry_core::servers::secrets::set(&secret_id, &p)?;
                    }
                    let d = db::find_driver(&info.name)?;
                    let ssh = (!ssh_server.is_empty()).then_some(Ssh {
                        server: ssh_server,
                        key_file: None,
                        secret: None,
                    });
                    db::connect(&*d, fields, mac, true, Some(&secret_id), allow, ssh)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match got {
                    Ok((s, allow)) => {
                        this.note = None;
                        this.saved.retain(|x| x.secret != saved.secret);
                        this.saved.insert(0, saved);
                        this.saved.truncate(12);
                        cx.emit(ConnectEvent::Kept(this.saved.clone()));
                        cx.emit(ConnectEvent::Opened {
                            session: Arc::from(s),
                            allow,
                            title,
                        });
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn turn(&mut self, name: String, on: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { ext::turn(name, on) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(list) => {
                        this.exts = list;
                        this.load(cx);
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ConnectView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let choice = |id: (&'static str, usize), on: bool, words: String| {
            div()
                .id(id)
                .px_2()
                .h(px(24.))
                .flex()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(if on { t.accent } else { t.line })
                .when(on, |d| d.bg(t.selected))
                .child(words)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .bg(t.side)
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::Database, t.muted))
                    .child(div().text_base().child("Connect to a database"))
                    .child(div().flex_1())
                    .child(icon_button(
                        "dbc-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(ConnectEvent::Close)),
                    )),
            )
            .child(
                div()
                    .id("dbc-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .max_w(px(680.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().flex().flex_row().flex_wrap().gap_1().children(
                        self.drivers.iter().enumerate().map(|(i, d)| {
                            choice(("dbc-driver", i), i == self.driver, d.title.clone()).on_click(
                                cx.listener(move |this, _, _, cx| this.pick(i, None, cx)),
                            )
                        }),
                    ))
                    .children(self.fields.iter().map(|(_, _, label, f)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(t.muted).child(label.clone()))
                            .child(f.clone())
                    }))
                    .child(div().flex().flex_col().child(self.ssh.clone()))
                    .child(
                        div()
                            .id("dbc-allow")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(check_box(self.allow, t))
                            .child("Allow changes (a statement that destroys something is confirmed first)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.allow = !this.allow;
                                cx.notify();
                            })),
                    )
                    .child(div().flex().flex_row().child(word_button(
                        "dbc-connect",
                        Some(Icon::Plug),
                        if self.busy { "Connecting…" } else { "Connect" },
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.connect(cx)),
                    )))
                    .when_some(self.note.clone(), |d, (w, bad)| {
                        d.child(div().text_color(if bad { t.danger } else { t.muted }).child(w))
                    })
                    .when(!self.saved.is_empty(), |d| {
                        d.child(div().pt_2().text_color(t.muted).child("Used before"))
                            .children(self.saved.iter().enumerate().map(|(i, s)| {
                                let (s1, gone) = (s.clone(), s.secret.clone());
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(div().flex_1().truncate().child(s.title()))
                                    .child(word_button(
                                        ("dbc-use", i),
                                        None,
                                        "Use",
                                        false,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            if let Some(at) =
                                                this.drivers.iter().position(|d| d.name == s1.driver)
                                            {
                                                this.pick(at, Some(&s1), cx)
                                            }
                                        }),
                                    ))
                                    .child(icon_button(
                                        ("dbc-forget", i),
                                        Icon::Close,
                                        "Forget this connection and its password",
                                        true,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            let _ = ferry_core::servers::secrets::clear(&gone);
                                            this.saved.retain(|x| x.secret != gone);
                                            cx.emit(ConnectEvent::Kept(this.saved.clone()));
                                            cx.notify();
                                        }),
                                    ))
                            }))
                    })
                    .when(!self.exts.is_empty(), |d| {
                        d.child(
                            div()
                                .pt_2()
                                .text_color(t.muted)
                                .child("Extension drivers in the app's folder"),
                        )
                        .children(self.exts.iter().enumerate().map(|(i, e)| {
                            let (name, on) = (e.name.clone(), e.on);
                            div()
                                .id(("dbc-ext", i))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(check_box(e.on, t))
                                .child(e.title.clone().unwrap_or(e.name.clone()))
                                .when_some(e.problem.clone(), |d, p| {
                                    d.child(div().text_xs().text_color(t.danger).child(p))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.turn(name.clone(), !on, cx)
                                }))
                        }))
                    }),
            )
    }
}
