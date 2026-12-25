//! The form that adds or changes a server connection: its type, address, folder and how it logs in.
//! The window keeps the list and connects (`app::Ferry`, with ferry-core's `servers::conns`); a
//! password typed here goes to the system's keychain or Ferry's own file, as chosen, never to the list.

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{Theme, theme};
use crate::widgets::Named as _;
use crate::widgets::{icon_button, word_button};
use ferry_core::servers::conns::{Auth, Conn, ConnKind};
use ferry_core::servers::secrets::{self, Place};
use gpui::{
    App, Context, Entity, EventEmitter, Focusable, SharedString, Subscription, Window, div,
    prelude::*, px,
};

pub enum FormEvent {
    /// Keep `conn` (and save `password` for it, when one was typed), then connect it.
    Save {
        conn: Box<Conn>,
        password: String,
        /// Where its password is kept, one saved before moved there.
        place: Place,
    },
    Cancel,
    /// Try `conn` with `password` (empty: the one saved), keeping neither: `tested` says how it
    /// went.
    Test {
        conn: Box<Conn>,
        password: String,
    },
}

pub struct ServerForm {
    conn: Conn,
    /// How it logged in when the form opened: what's saved is for that.
    was: (ConnKind, Auth),
    is_new: bool,
    /// The type's list, open where its button was clicked.
    kind_menu: Option<gpui::Point<gpui::Pixels>>,
    label: Entity<TextField>,
    /// The whole web address, for the kinds at one (`ConnKind::web`); the others have `host` and
    /// `port`.
    address: Entity<TextField>,
    host: Entity<TextField>,
    port: Entity<TextField>,
    user: Entity<TextField>,
    share: Entity<TextField>,
    region: Entity<TextField>,
    domain: Entity<TextField>,
    key_file: Entity<TextField>,
    password: Entity<TextField>,
    /// Where its password is kept.
    place: Place,
    error: Option<String>,
    /// A test of the settings under way, and the word when one worked.
    testing: bool,
    worked: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FormEvent> for ServerForm {}

/// The ways each type of connection can log in.
fn auth_choices(kind: ConnKind) -> &'static [(Auth, &'static str)] {
    match kind {
        ConnKind::Sftp => &[
            (Auth::System, "This computer's ssh keys"),
            (Auth::Password, "Password"),
            (Auth::Key, "Key file"),
        ],
        ConnKind::Smb => &[
            (Auth::System, "Ask when connecting"),
            (Auth::Password, "Password"),
        ],
        ConnKind::Nfs => &[(Auth::System, "No login")],
        ConnKind::Everything | ConnKind::WebDav => &[
            (Auth::System, "No login"),
            (Auth::Password, "User name and password"),
        ],
        ConnKind::Ftp => &[
            (Auth::System, "Anonymous"),
            (Auth::Password, "User name and password"),
        ],
        ConnKind::S3 => &[(Auth::Password, "Access key")],
        ConnKind::Fsd => &[
            (Auth::System, "No login"),
            (Auth::Password, "Token"),
            (Auth::Account, "User name and password"),
        ],
    }
}

fn default_port(kind: ConnKind) -> &'static str {
    match kind {
        ConnKind::Sftp => "22",
        ConnKind::Smb => "445",
        ConnKind::Ftp => "21",
        _ => "80",
    }
}

impl ServerForm {
    /// The form for `conn` (a new one when `is_new`).
    pub fn new(conn: Conn, is_new: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |text: &str, cx: &mut Context<Self>| {
            let t = text.to_string();
            cx.new(|cx| TextField::new(&t, t.len()..t.len(), cx))
        };
        let port = conn.port.map(|p| p.to_string()).unwrap_or_default();
        let web = conn.kind.web();
        // A web address holds its folder; S3's bucket has its own box.
        let share = match conn.kind {
            ConnKind::WebDav | ConnKind::Fsd => "",
            _ => &conn.share,
        };
        let fields = [
            field(&conn.label, cx),
            field(
                &if web {
                    conn.web_address()
                } else {
                    String::new()
                },
                cx,
            ),
            field(&conn.host, cx),
            field(&port, cx),
            field(&conn.user, cx),
            field(share, cx),
            field(&conn.region, cx),
            field(&conn.domain, cx),
            field(&conn.key_file, cx),
            cx.new(|cx| TextField::new("", 0..0, cx).masked()),
        ];
        // Enter in any field saves; Escape cancels.
        let subs = fields
            .iter()
            .map(|f| {
                cx.subscribe(f, |this, _, ev: &FieldEvent, cx| match ev {
                    FieldEvent::Submit(_) => this.save(cx),
                    FieldEvent::Cancel => cx.emit(FormEvent::Cancel),
                    // What the address says of https is shown under it.
                    FieldEvent::Changed(_) => cx.notify(),
                })
            })
            .collect();
        let [
            label,
            address,
            host,
            port,
            user,
            share,
            region,
            domain,
            key_file,
            password,
        ] = fields;
        window.focus(&if web { &address } else { &host }.focus_handle(cx), cx);
        let place = if conn.saved {
            secrets::place(&conn.id)
        } else {
            default_place(cx)
        };
        let mut this = ServerForm {
            place,
            was: (conn.kind, conn.auth),
            conn,
            is_new,
            kind_menu: None,
            label,
            address,
            host,
            port,
            user,
            share,
            region,
            domain,
            key_file,
            password,
            error: None,
            testing: false,
            worked: false,
            _subs: subs,
        };
        this.hints(cx);
        this
    }

    /// Fills in the examples each field shows while empty, which depend on the type.
    fn hints(&mut self, cx: &mut Context<Self>) {
        let c = &self.conn;
        let hint = |f: &Entity<TextField>, h: String, cx: &mut Context<Self>| {
            f.update(cx, |f, cx| {
                f.set_hint(h);
                cx.notify();
            })
        };
        let host = match c.kind {
            ConnKind::Sftp => "server, or a host from ~/.ssh/config",
            _ => "nas.local or 192.168.1.10",
        };
        hint(&self.label, "Its address when empty".into(), cx);
        let address = match c.kind {
            ConnKind::S3 => "https://s3.us-east-1.amazonaws.com",
            ConnKind::Fsd if c.grpc => "http://nas.local:7701",
            ConnKind::Fsd => "http://nas.local:7700",
            _ => "https://nas.local:8443/remote.php/dav/files/me",
        };
        hint(&self.address, address.into(), cx);
        hint(&self.host, host.into(), cx);
        hint(&self.port, default_port(c.kind).into(), cx);
        let user = match c.kind {
            ConnKind::S3 => "AKIA…",
            ConnKind::Sftp => "As in ~/.ssh/config when empty",
            _ => "me",
        };
        hint(&self.user, user.into(), cx);
        let share = match c.kind {
            ConnKind::Smb => "Photos",
            ConnKind::Nfs => "/export/photos",
            ConnKind::S3 => "my-bucket",
            _ => "",
        };
        hint(&self.share, share.into(), cx);
        hint(
            &self.region,
            "us-east-1 (auto for Cloudflare R2)".into(),
            cx,
        );
        hint(&self.domain, "Only if the server wants one".into(), cx);
        hint(&self.key_file, "~/.ssh/id_ed25519".into(), cx);
        let secret = match (c.saved && !self.other_secret(), c.auth) {
            (true, _) => "Saved. Type a new one to replace it.",
            (false, Auth::Key) => "Only if the key has one",
            _ => "",
        };
        hint(&self.password, secret.into(), cx);
        // One in Ferry's file can be seen; the keychain's stays there.
        let seen = c.saved && !self.other_secret() && secrets::place(&c.id) == Place::Ferry;
        let id = c.id.clone();
        self.password.update(cx, |f, _| {
            f.set_saved(seen.then(|| Box::new(move || secrets::reveal(&id)) as Box<_>))
        });
    }

    /// What's saved was for fsd's other login: a token isn't a password, nor the other way round.
    fn other_secret(&self) -> bool {
        let c = &self.conn;
        c.saved
            && (c.auth == Auth::Account || self.was.1 == Auth::Account)
            && self.was != (c.kind, c.auth)
    }

    fn set_kind(&mut self, kind: ConnKind, cx: &mut Context<Self>) {
        // The server typed goes along between the one box and the two.
        let put = |f: &Entity<TextField>, text: &str, cx: &mut Context<Self>| {
            f.update(cx, |f, cx| f.set_text(text, cx))
        };
        match (self.conn.kind.web(), kind.web()) {
            (false, true) => {
                let host = self.host.read(cx).text().trim().to_string();
                let port = self.port.read(cx).text().trim().to_string();
                let whole = host.is_empty() || port.is_empty() || host.contains("://");
                let text = if whole {
                    host
                } else {
                    format!("{host}:{port}")
                };
                put(&self.address, &text, cx);
            }
            (true, false) => {
                let mut c = self.conn.clone();
                if c.set_web_address(self.address.read(cx).text()).is_ok() {
                    put(&self.host, &c.host, cx);
                    let port = c.port.map(|p| p.to_string()).unwrap_or_default();
                    put(&self.port, &port, cx);
                }
            }
            _ => {}
        }
        self.conn.set_kind(kind);
        if !auth_choices(kind).iter().any(|(a, _)| *a == self.conn.auth) {
            self.conn.auth = auth_choices(kind)[0].0;
        }
        self.hints(cx);
        cx.notify();
    }

    /// Puts the server typed in `c`: its web address, or its name and port.
    fn read_server(&self, c: &mut Conn, cx: &Context<Self>) -> Result<(), &'static str> {
        if c.kind.web() {
            return c.set_web_address(self.address.read(cx).text());
        }
        c.host = self.host.read(cx).text().trim().to_string();
        c.port = match self.port.read(cx).text().trim() {
            "" => None,
            port => match port.parse::<u16>() {
                Ok(p) if p > 0 => Some(p),
                _ => return Err("The port is a number from 1 to 65535."),
            },
        };
        Ok(())
    }

    /// Whether it's over TLS: its web address is https, or FTPS is ticked.
    fn encrypted(&self, cx: &Context<Self>) -> bool {
        let mut c = self.conn.clone();
        match c.kind {
            ConnKind::Ftp => c.tls,
            k if k.web() => {
                let read = c.set_web_address(self.address.read(cx).text());
                read.is_ok() && c.tls && !c.host.is_empty()
            }
            _ => false,
        }
    }

    /// Whether the web address typed is encrypted, said under its box.
    fn says_https(&self, cx: &Context<Self>) -> &'static str {
        let mut c = self.conn.clone();
        match c.set_web_address(self.address.read(cx).text()) {
            Ok(()) if c.host.is_empty() => {
                "Start it with https:// when it's encrypted, http:// when it isn't."
            }
            Ok(()) if c.tls => "Encrypted (https).",
            Ok(()) => "Not encrypted (http): use it only on a network you trust.",
            Err(e) => e,
        }
    }

    /// Says why not, or asks the window to keep and connect it.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if let Some((c, password)) = self.read(cx) {
            cx.emit(FormEvent::Save {
                conn: Box::new(c),
                password,
                place: self.place,
            });
        }
    }

    /// Says why not, or asks the window to try the settings as they are, keeping nothing.
    pub fn test(&mut self, cx: &mut Context<Self>) {
        if self.testing {
            return;
        }
        self.worked = false;
        if let Some((c, password)) = self.read(cx) {
            self.testing = true;
            self.error = None;
            cx.notify();
            cx.emit(FormEvent::Test {
                conn: Box::new(c),
                password,
            });
        }
    }

    /// How a test went.
    pub fn tested(&mut self, got: Result<(), String>, cx: &mut Context<Self>) {
        self.testing = false;
        self.worked = got.is_ok();
        self.error = got.err();
        cx.notify();
    }

    /// The connection as the form says, and the password typed; else says what's missing.
    fn read(&mut self, cx: &mut Context<Self>) -> Option<(Conn, String)> {
        let text = |f: &Entity<TextField>, cx: &Context<Self>| f.read(cx).text().trim().to_string();
        let mut c = self.conn.clone();
        c.label = text(&self.label, cx);
        c.share = text(&self.share, cx).trim_matches('/').to_string();
        if let Err(e) = self.read_server(&mut c, cx) {
            self.error = Some(e.into());
            cx.notify();
            return None;
        }
        c.user = text(&self.user, cx);
        // Not shown, so not kept: the address would name a user that isn't used.
        if c.kind == ConnKind::Fsd && c.auth != Auth::Account {
            c.user.clear();
        }
        c.region = text(&self.region, cx);
        c.domain = text(&self.domain, cx);
        c.key_file = text(&self.key_file, cx);
        if let Some(p) = c.problem() {
            self.error = Some(p.into());
            cx.notify();
            return None;
        }
        let password = self.password.read(cx).text().to_string();
        let needs_new = self.other_secret() || (c.auth == Auth::Account && !c.saved);
        if needs_new && c.auth != Auth::System && password.is_empty() {
            let what = if c.kind == ConnKind::Fsd && c.auth == Auth::Password {
                "Enter the Ferry server's token."
            } else {
                "Enter the password."
            };
            self.error = Some(what.into());
            cx.notify();
            return None;
        }
        Some((c, password))
    }

    /// Shown by the window when keeping it failed (a duplicate, the keychain).
    pub fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.error = Some(why);
        cx.notify();
    }
}

fn label(words: impl Into<SharedString>, t: Theme) -> impl IntoElement {
    div().text_xs().text_color(t.muted).child(words.into())
}

fn row(words: &'static str, field: Entity<TextField>, t: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(label(words, t))
        .child(crate::text_field::named(words, field))
}

/// Where a new connection's password is kept, unless its form says otherwise: where it was last
/// chosen to be, for any connection.
pub fn default_place(cx: &App) -> Place {
    if crate::settings::prefs_ref(cx).secrets_in_ferry {
        Place::Ferry
    } else {
        Place::Keychain
    }
}

/// The choice of where a connection's password is kept, for its form. The next new connection's
/// form starts with what's picked.
pub fn place_choice(
    place: Place,
    t: Theme,
    pick: impl Fn(Place, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let button = |id: &'static str, words, p: Place| {
        let pick = pick.clone();
        choice(id, words, place == p, t, move |_, w, cx| {
            let in_ferry = p == Place::Ferry;
            if crate::settings::prefs_ref(cx).secrets_in_ferry != in_ferry {
                let mut prefs = crate::settings::prefs(cx);
                prefs.secrets_in_ferry = in_ferry;
                cx.set_global(prefs);
            }
            pick(p, w, cx)
        })
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(label("Keep the password in", t))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap_1()
                .child(button("place-ferry", "Ferry, encrypted", Place::Ferry))
                .child(button(
                    "place-keychain",
                    "The system's keychain",
                    Place::Keychain,
                )),
        )
        .when(place == Place::Ferry, |d| {
            d.child(label(
                "In a file that only opens on this computer, so a copy of it is no use elsewhere. \
                 Programs run from your account could still read the password.",
                t,
            ))
        })
}

/// A yes or no: a check box before its words, both clicked.
fn ticked(
    id: &'static str,
    words: &'static str,
    on: bool,
    t: Theme,
    flip: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .check_named(words, on)
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .child(crate::widgets::check_box(on, t))
        .child(words)
        .on_click(flip)
}

/// A choice among a few, as a row of buttons with the chosen one marked.
fn choice(
    id: impl Into<SharedString>,
    words: &'static str,
    chosen: bool,
    t: Theme,
    pick: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id: SharedString = id.into();
    div()
        .id(id.clone())
        .named(gpui::Role::RadioButton, words)
        .reached()
        .aria_toggled(chosen.into())
        .flex_none()
        .px_2()
        // As tall as the form's Cancel and Save.
        .h(px(crate::theme::size::CTL_SM))
        .flex()
        .items_center()
        // One line each, so a long one isn't squeezed onto two in a box of one's height.
        .whitespace_nowrap()
        .rounded(crate::theme::size::r6())
        .border_1()
        .border_color(if chosen { t.accent } else { t.line_strong })
        .when(chosen, |d| d.bg(t.selected))
        .when(!chosen, |d| d.hover(|s| s.bg(t.hover)))
        .debug_selector({
            let id = id.clone();
            move || id.to_string()
        })
        .child(words)
        .on_click(pick)
}

impl Render for ServerForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let c = self.conn.clone();
        // The type: a button showing it, which opens the list of them.
        let kinds = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label("Type", t))
            .child(crate::widgets::dropdown_box(
                "kind",
                c.kind.label(),
                t,
                cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                    this.kind_menu = Some(ev.position());
                    cx.notify();
                }),
            ));
        let kind_menu = self.kind_menu.map(|at| {
            let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
            crate::widgets::dropdown(
                "kind-menu",
                at,
                ConnKind::ALL.iter().map(|k| k.label().into()).collect(),
                ConnKind::ALL.iter().position(|&k| k == c.kind).unwrap_or(0),
                t,
                5,
                move |i, _, cx| {
                    let _ = me.update(cx, |this, cx| this.set_kind(ConnKind::ALL[i], cx));
                },
                move |_, cx| {
                    let _ = me2.update(cx, |this, cx| {
                        this.kind_menu = None;
                        cx.notify();
                    });
                },
            )
        });
        let share_label = match c.kind {
            ConnKind::Smb => Some("Shared folder"),
            ConnKind::Nfs => Some("Exported folder"),
            ConnKind::S3 => Some("Bucket"),
            _ => None,
        };
        let choices = auth_choices(c.kind);
        let shows_user = match c.kind {
            ConnKind::Fsd => c.auth == Auth::Account,
            ConnKind::Sftp | ConnKind::Smb => true,
            _ => c.auth != Auth::System,
        };
        let secret_label = match (c.kind, c.auth) {
            (_, Auth::Key) => "Passphrase",
            (ConnKind::S3, _) => "Secret access key",
            (ConnKind::Fsd, Auth::Password) => "Token",
            _ => "Password",
        };
        // The fields shown, in order, for Tab.
        let mut shown = vec![self.label.clone()];
        let server = if c.kind.web() {
            shown.push(self.address.clone());
            row("Address", self.address.clone(), t).child(label(self.says_https(cx), t))
        } else {
            shown.push(self.host.clone());
            let port = (c.kind != ConnKind::Nfs).then(|| {
                shown.push(self.port.clone());
                div().w(px(90.)).child(row("Port", self.port.clone(), t))
            });
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(div().flex_1().child(row("Server", self.host.clone(), t)))
                .children(port)
        };
        let mut form = crate::widgets::dialog_box(t, 520.)
            .id("server-form")
            .role(gpui::Role::Dialog)
            .aria_label(if self.is_new {
                "New connection"
            } else {
                "Edit connection"
            })
            .max_h(px(620.))
            .overflow_y_scroll()
            .wheel_on_axis()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .child(crate::widgets::dialog_title(if self.is_new {
                                "New connection"
                            } else {
                                "Change connection"
                            })),
                    )
                    .child(icon_button(
                        "form-close",
                        Icon::Close,
                        "Cancel",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(div().w(px(170.)).child(kinds))
                    .child(
                        div()
                            .flex_1()
                            .child(row("Name (optional)", self.label.clone(), t)),
                    ),
            )
            .child(server);
        if let Some(l) = share_label {
            shown.push(self.share.clone());
            form = form.child(row(l, self.share.clone(), t));
        }
        if c.kind == ConnKind::S3 {
            shown.push(self.region.clone());
            form = form.child(row("Region", self.region.clone(), t));
        }
        if c.kind == ConnKind::Ftp {
            form = form.child(ticked(
                "tls",
                "Encrypted (FTPS)",
                c.tls,
                t,
                cx.listener(|this, _, _, cx| {
                    this.conn.tls = !this.conn.tls;
                    this.hints(cx);
                    cx.notify();
                }),
            ));
        }
        if c.kind == ConnKind::Fsd {
            form = form.child(ticked(
                "grpc",
                "Through its gRPC API, which also changes files (port 7701)",
                c.grpc,
                t,
                cx.listener(|this, _, _, cx| {
                    this.conn.grpc = !this.conn.grpc;
                    this.hints(cx);
                    cx.notify();
                }),
            ));
        }
        if self.encrypted(cx) {
            form = form.child(ticked(
                "trust",
                "Trust this server's certificate",
                c.trust,
                t,
                cx.listener(|this, _, _, cx| {
                    this.conn.trust = !this.conn.trust;
                    cx.notify();
                }),
            ));
        }
        if choices.len() > 1 {
            form = form.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(label("Sign in with", t))
                    .child(div().flex().flex_row().flex_wrap().gap_1().children(
                        choices.iter().map(|&(a, words)| {
                            choice(
                                format!("auth-{words}"),
                                words,
                                c.auth == a,
                                t,
                                cx.listener(move |this, _, _, cx| {
                                    this.conn.auth = a;
                                    this.hints(cx);
                                    cx.notify();
                                }),
                            )
                        }),
                    )),
            );
        }
        if shows_user {
            let words = if c.kind == ConnKind::S3 {
                "Access key ID"
            } else {
                "User name"
            };
            shown.push(self.user.clone());
            form = form.child(row(words, self.user.clone(), t));
        }
        if c.kind == ConnKind::Smb && c.auth == Auth::Password {
            shown.push(self.domain.clone());
            form = form.child(row("Domain or workgroup", self.domain.clone(), t));
        }
        if c.auth == Auth::Key {
            shown.push(self.key_file.clone());
            form = form.child(row("Key file", self.key_file.clone(), t));
        }
        if c.auth != Auth::System {
            shown.push(self.password.clone());
            let me = cx.entity().downgrade();
            form = form
                .child(row(secret_label, self.password.clone(), t))
                .child(place_choice(self.place, t, move |p, _, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.place = p;
                        cx.notify();
                    });
                }));
        }
        let form = crate::text_field::tab_between(form, shown)
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_color(t.danger).child(e))
            })
            .when(self.worked, |d| {
                d.child(
                    div()
                        .text_color(t.muted)
                        .child("Connected: these settings work."),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    // A share would be mounted to be tried: Add does that.
                    .when(!c.kind.mounted(), |d| {
                        d.child(word_button(
                            "form-test",
                            Some(Icon::Check),
                            if self.testing {
                                "Connecting…"
                            } else {
                                "Test connection"
                            },
                            false,
                            t,
                            cx.listener(|this, _, _, cx| this.test(cx)),
                        ))
                    })
                    .child(div().flex_1())
                    .child(word_button(
                        "form-cancel",
                        None,
                        "Cancel",
                        false,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel)),
                    ))
                    .child(word_button(
                        "form-save",
                        Some(Icon::Plug),
                        if self.is_new { "Add" } else { "Save" },
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.save(cx)),
                    )),
            )
            .scrollbars();
        // The Kind menu beside the form, not in it: in a form scrolled down GPUI moves what's
        // drawn over everything up by as much.
        div().child(form).children(kind_menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A web address is one box, and the server typed goes along when the type changes.
    #[gpui::test]
    fn a_web_address_is_one_box(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        let (form, cx) = cx.add_window_view(|window, cx| {
            let mut c = Conn::new(ConnKind::WebDav);
            c.set_web_address("https://nas:8443/dav").unwrap();
            ServerForm::new(c, true, window, cx)
        });
        let saved = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let got = saved.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&form, move |_, ev: &FormEvent, _| {
                if let FormEvent::Save { conn, .. } = ev {
                    got.borrow_mut().push(conn.addr());
                }
            })
        });
        form.update(cx, |f, cx| {
            assert_eq!(f.address.read(cx).text(), "https://nas:8443/dav");
            assert_eq!(f.says_https(cx), "Encrypted (https).");
            assert!(f.encrypted(cx), "its certificate can be trusted");
            f.save(cx);
            f.address
                .update(cx, |a, cx| a.set_text("http://nas/files", cx));
            assert!(f.says_https(cx).starts_with("Not encrypted"));
            assert!(!f.encrypted(cx));
            f.save(cx);
            f.address
                .update(cx, |a, cx| a.set_text("https://nas:port", cx));
            f.save(cx);
            assert!(f.error.is_some());
            f.address
                .update(cx, |a, cx| a.set_text("http://nas:8080", cx));
            f.set_kind(ConnKind::Ftp, cx);
            assert_eq!(f.host.read(cx).text(), "nas");
            assert_eq!(f.port.read(cx).text(), "8080");
            f.set_kind(ConnKind::Fsd, cx);
            assert_eq!(f.address.read(cx).text(), "nas:8080");
            f.save(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            *saved.borrow(),
            [
                "https://nas:8443/dav",
                "http://nas/files",
                "http://nas:8080"
            ]
        );
    }

    /// A new connection's password goes where the last one's did, or where its form is told.
    #[gpui::test]
    fn a_new_connection_is_saved_with_the_place_chosen(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs {
                secrets_in_ferry: true,
                ..Default::default()
            });
        });
        let (form, cx) = cx.add_window_view(|window, cx| {
            let mut c = Conn::from_address("me@box");
            c.auth = Auth::Password;
            ServerForm::new(c, true, window, cx)
        });
        let saved = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let got = saved.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&form, move |_, ev: &FormEvent, _| {
                if let FormEvent::Save {
                    password, place, ..
                } = ev
                {
                    got.borrow_mut().push((password.clone(), *place));
                }
            })
        });
        form.update(cx, |f, cx| {
            f.password.update(cx, |p, cx| p.set_text("pw", cx));
            f.save(cx);
            f.place = Place::Keychain;
            f.save(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            *saved.borrow(),
            [
                ("pw".to_string(), Place::Ferry),
                ("pw".to_string(), Place::Keychain)
            ]
        );
    }

    /// The ways to sign in are buttons of one height, however long their words, and Cancel and
    /// Add are as tall.
    #[gpui::test]
    fn the_forms_buttons_are_one_height(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        let (_form, cx) = cx.add_window_view(|window, cx| {
            ServerForm::new(Conn::new(ConnKind::Sftp), true, window, cx)
        });
        cx.run_until_parked();
        let h: Vec<f32> = auth_choices(ConnKind::Sftp)
            .iter()
            .map(|(_, w)| {
                let id: &'static str = format!("auth-{w}").leak();
                f32::from(cx.debug_bounds(id).unwrap().size.height)
            })
            .collect();
        assert!(h.iter().all(|x| (x - h[0]).abs() < 0.5), "{h:?}");
        let b: Vec<f32> = ["word-Cancel", "word-Add"]
            .iter()
            .map(|id| f32::from(cx.debug_bounds(id).unwrap().size.height))
            .collect();
        assert_eq!(b, [h[0], h[0]], "Cancel and Add as tall as the choices");
    }

    /// Test connection asks the window to try what's typed, password and all, and says how it
    /// went; nothing is kept.
    #[gpui::test]
    fn a_test_tries_what_is_typed(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        let (form, cx) = cx.add_window_view(|window, cx| {
            let mut c = Conn::from_address("me@box");
            c.auth = Auth::Password;
            ServerForm::new(c, true, window, cx)
        });
        let asked = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let got = asked.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&form, move |_, ev: &FormEvent, _| match ev {
                FormEvent::Test { conn, password } => {
                    got.borrow_mut().push((conn.addr(), password.clone()))
                }
                FormEvent::Save { .. } => panic!("a test keeps nothing"),
                FormEvent::Cancel => {}
            })
        });
        form.update(cx, |f, cx| {
            f.password.update(cx, |p, cx| p.set_text("pw", cx));
            f.test(cx);
            assert!(f.testing);
            // Clicked again meanwhile: once is enough.
            f.test(cx);
            f.tested(Err("No answer.".into()), cx);
            assert_eq!(f.error.as_deref(), Some("No answer."));
            assert!(!f.testing && !f.worked);
            f.test(cx);
            f.tested(Ok(()), cx);
            assert!(f.worked && f.error.is_none());
        });
        cx.run_until_parked();
        let a = asked.borrow();
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].1, "pw");
    }
}
