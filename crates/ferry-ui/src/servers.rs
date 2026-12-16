//! The form that adds or changes a server connection: its type, address, folder and how it logs in.
//! The window keeps the list and connects (`app::Ferry`, with ferry-core's `servers::conns`); a
//! password typed here goes to the system's keychain or Ferry's own file, as chosen, never to the list.

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, Theme};
use crate::widgets::{icon_button, word_button};
use ferry_core::servers::conns::{Auth, Conn, ConnKind};
use ferry_core::servers::secrets::{self, Place};
use gpui::{
    div, prelude::*, px, App, Context, Entity, EventEmitter, Focusable, SharedString, Subscription,
    Window,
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
}

pub struct ServerForm {
    conn: Conn,
    /// How it logged in when the form opened: what's saved is for that.
    was: (ConnKind, Auth),
    is_new: bool,
    /// The type's list, open where its button was clicked.
    kind_menu: Option<gpui::Point<gpui::Pixels>>,
    label: Entity<TextField>,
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

fn default_port(kind: ConnKind, tls: bool) -> &'static str {
    match (kind, tls) {
        (ConnKind::Sftp, _) => "22",
        (ConnKind::Smb, _) => "445",
        (ConnKind::Ftp, _) => "21",
        (ConnKind::Fsd, _) => "7700",
        (ConnKind::WebDav | ConnKind::S3, true) => "443",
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
        let host = field(&conn.host, cx);
        let fields = [
            field(&conn.label, cx),
            host.clone(),
            field(&port, cx),
            field(&conn.user, cx),
            field(&conn.share, cx),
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
                    FieldEvent::Changed(_) => {}
                })
            })
            .collect();
        window.focus(&host.focus_handle(cx));
        let [label, host, port, user, share, region, domain, key_file, password] = fields;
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
            host,
            port,
            user,
            share,
            region,
            domain,
            key_file,
            password,
            error: None,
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
            ConnKind::S3 => "s3.us-east-1.amazonaws.com",
            ConnKind::Sftp => "server, or a host from ~/.ssh/config",
            _ => "nas.local or 192.168.1.10",
        };
        hint(&self.label, "Its address when empty".into(), cx);
        hint(&self.host, host.into(), cx);
        hint(&self.port, default_port(c.kind, c.tls).into(), cx);
        let user = match c.kind {
            ConnKind::S3 => "AKIA…",
            ConnKind::Sftp => "As in ~/.ssh/config when empty",
            _ => "me",
        };
        hint(&self.user, user.into(), cx);
        let share = match c.kind {
            ConnKind::Smb => "Photos",
            ConnKind::Nfs => "/export/photos",
            ConnKind::WebDav => "Empty for the top, or like remote.php/dav/files/me",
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
        // One in Ferry's file isn't encrypted, so it can be seen; the keychain's stays there.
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
        self.conn.set_kind(kind);
        if !auth_choices(kind).iter().any(|(a, _)| *a == self.conn.auth) {
            self.conn.auth = auth_choices(kind)[0].0;
        }
        self.hints(cx);
        cx.notify();
    }

    /// Says why not, or asks the window to keep and connect it.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        let text = |f: &Entity<TextField>, cx: &Context<Self>| f.read(cx).text().trim().to_string();
        let mut c = self.conn.clone();
        c.label = text(&self.label, cx);
        c.host = text(&self.host, cx);
        let port = text(&self.port, cx);
        c.port = if port.is_empty() {
            None
        } else {
            match port.parse::<u16>() {
                Ok(p) if p > 0 => Some(p),
                _ => {
                    self.error = Some("The port is a number from 1 to 65535.".into());
                    cx.notify();
                    return;
                }
            }
        };
        c.user = text(&self.user, cx);
        // Not shown, so not kept: the address would name a user that isn't used.
        if c.kind == ConnKind::Fsd && c.auth != Auth::Account {
            c.user.clear();
        }
        c.share = text(&self.share, cx).trim_matches('/').to_string();
        c.region = text(&self.region, cx);
        c.domain = text(&self.domain, cx);
        c.key_file = text(&self.key_file, cx);
        if let Some(p) = c.problem() {
            self.error = Some(p.into());
            cx.notify();
            return;
        }
        let password = self.password.read(cx).text().to_string();
        let needs_new = self.other_secret() || (c.auth == Auth::Account && !c.saved);
        if needs_new && c.auth != Auth::System && password.is_empty() {
            let what = if c.kind == ConnKind::Fsd && c.auth == Auth::Password {
                "Enter fsd's token."
            } else {
                "Enter the password."
            };
            self.error = Some(what.into());
            cx.notify();
            return;
        }
        cx.emit(FormEvent::Save {
            conn: Box::new(c),
            password,
            place: self.place,
        });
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
        .child(field)
}

/// Where a new connection's password is kept, unless its form says otherwise.
pub fn default_place(cx: &App) -> Place {
    if crate::settings::prefs_ref(cx).secrets_in_ferry {
        Place::Ferry
    } else {
        Place::Keychain
    }
}

/// The choice of where a connection's password is kept, for its form.
pub fn place_choice(
    place: Place,
    t: Theme,
    pick: impl Fn(Place, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let button = |id: &'static str, words, p: Place| {
        let pick = pick.clone();
        choice(id, words, place == p, t, move |_, w, cx| pick(p, w, cx))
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
                .child(button(
                    "place-keychain",
                    "The system's keychain",
                    Place::Keychain,
                ))
                .child(button("place-ferry", "Ferry, not encrypted", Place::Ferry)),
        )
        .when(place == Place::Ferry, |d| {
            d.child(label(
                "In a file only your account can read. Anyone using your account, or a copy of \
                 its files, can read the password.",
                t,
            ))
        })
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
        .id(id)
        .px_2()
        .h(px(24.))
        .flex()
        .items_center()
        .rounded(crate::theme::size::r6())
        .border_1()
        .border_color(if chosen { t.accent } else { t.line_strong })
        .when(chosen, |d| d.bg(t.selected))
        .when(!chosen, |d| d.hover(|s| s.bg(t.hover)))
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
            .child(
                div()
                    .id("kind")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(crate::theme::size::CTL_MD))
                    .rounded(crate::theme::size::r8())
                    .border_1()
                    .border_color(t.line_strong)
                    .hover(|s| s.bg(t.hover))
                    .child(div().flex_1().child(c.kind.label()))
                    .child(crate::widgets::sized_icon(Icon::Down, 12., t.muted))
                    .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                        this.kind_menu = Some(ev.position());
                        cx.notify();
                    })),
            );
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
            ConnKind::WebDav => Some("Folder"),
            ConnKind::S3 => Some("Bucket"),
            _ => None,
        };
        let tls_label = match c.kind {
            ConnKind::Ftp => Some("Encrypted (FTPS)"),
            ConnKind::WebDav | ConnKind::S3 | ConnKind::Fsd => Some("Encrypted (https)"),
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
        let mut shown = vec![self.label.clone(), self.host.clone()];
        if c.kind != ConnKind::Nfs {
            shown.push(self.port.clone());
        }
        let mut form = crate::widgets::dialog_box(t, 520.)
            .id("server-form")
            .max_h(px(620.))
            .overflow_y_scroll()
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
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(div().flex_1().child(row("Server", self.host.clone(), t)))
                    .when(c.kind != ConnKind::Nfs, |d| {
                        d.child(div().w(px(90.)).child(row("Port", self.port.clone(), t)))
                    }),
            );
        if let Some(l) = share_label {
            shown.push(self.share.clone());
            form = form.child(row(l, self.share.clone(), t));
        }
        if c.kind == ConnKind::S3 {
            shown.push(self.region.clone());
            form = form.child(row("Region", self.region.clone(), t));
        }
        if let Some(l) = tls_label {
            form = form.child(choice(
                "tls",
                l,
                c.tls,
                t,
                cx.listener(|this, _, _, cx| {
                    this.conn.tls = !this.conn.tls;
                    this.hints(cx);
                    cx.notify();
                }),
            ));
        }
        if c.kind == ConnKind::Ftp && c.tls {
            form = form.child(choice(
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
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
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

    /// A new connection's password goes where Settings says, or where its form is told.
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
}
