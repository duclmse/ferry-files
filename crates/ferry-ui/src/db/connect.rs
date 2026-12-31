//! Connecting to a database, in a dialog over the window: the types are the drivers there are
//! (SQLite, file indexes, the extension drivers that are on), each with the form it describes. The
//! password is kept in the system's keychain or Ferry's own file, an SSH server can be gone through,
//! and the extension drivers in the app's folder are turned on and off. ferry-core's `db::connect`
//! does the work.
//!
//! The connections kept are managed here too: listed on the left, each can be picked to change
//! it, named, tested, duplicated or forgotten (with its password).

use super::*;
use crate::scrollbar::WheelOnAxis;
use crate::widgets::check_box;
use ferry_core::db::{DriverInfo, Ssh, ext};
use ferry_core::servers::secrets::{self, Place};
use gpui::{App, SharedString};
use std::collections::HashMap;

/// A connection kept to use again: its name, the driver, its fields (no password: that's in
/// the keychain under `secret`), an SSH server to go through, whether it may change things and
/// the folder of its SQL scripts.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(from = "Kept")]
pub struct Saved {
    #[serde(default)]
    pub name: String,
    pub driver: String,
    pub fields: Vec<(String, String)>,
    #[serde(default)]
    pub ssh: String,
    pub secret: String,
    #[serde(default)]
    pub allow: bool,
    /// The folder of its SQL scripts (an app path on the computer); empty for the one made for
    /// it in the app's data. Two connections can share one.
    #[serde(default)]
    pub sql_dir: String,
}

/// A [`Saved`] as it was written, perhaps by an older Ferry.
#[derive(serde::Deserialize)]
struct Kept {
    #[serde(default)]
    name: String,
    driver: String,
    fields: Vec<(String, String)>,
    #[serde(default)]
    ssh: String,
    secret: String,
    #[serde(default)]
    allow: bool,
    #[serde(default)]
    sql_dir: String,
}

impl From<Kept> for Saved {
    /// With the driver as it's called now (`db::current_name`). A file list was opened with the
    /// index's driver before it had its own.
    fn from(k: Kept) -> Saved {
        let mut driver = db::current_name(&k.driver);
        if driver == "fsid"
            && let Some((_, path)) = k.fields.iter().find(|f| f.0 == "path")
        {
            driver = fsid::driver_for(path.trim());
        }
        Saved {
            driver: driver.to_string(),
            name: k.name,
            fields: k.fields,
            ssh: k.ssh,
            secret: k.secret,
            allow: k.allow,
            sql_dir: k.sql_dir,
        }
    }
}

impl Saved {
    /// A connection to the database file `path` on the computer, read with `driver` ("sqlite",
    /// "fsid"…), as the form keeps one: its file under "path", its keychain id from them.
    pub fn for_file(name: &str, driver: &str, path: &str, allow: bool, sql_dir: &str) -> Saved {
        Saved {
            name: name.trim().to_string(),
            driver: driver.to_string(),
            fields: vec![("path".into(), path.to_string())],
            ssh: String::new(),
            secret: format!("db:{driver}:path={path}"),
            allow,
            sql_dir: sql_dir.to_string(),
        }
    }

    /// What it's called: its name, else what it connects to.
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() {
            self.target()
        } else {
            self.name.trim().to_string()
        }
    }

    /// The folder its SQL scripts are kept in: the one picked, else the app's for its title (as
    /// it was named before drivers were shown by their own names, so the folder stays).
    pub fn scripts_dir(&self) -> String {
        if self.sql_dir.trim().is_empty() {
            let title = if self.name.trim().is_empty() {
                // As before it was an extension: an unnamed PostgreSQL connection's scripts are in
                // a folder of this name.
                let driver = match self.driver.as_str() {
                    "ferry-db-postgres" => "postgres",
                    d => d,
                };
                format!("{driver} · {}", self.what())
            } else {
                self.title()
            };
            ferry_core::db::script::dir_for(ferry_core::device::basename(&title))
        } else {
            self.sql_dir.trim().to_string()
        }
    }

    /// The driver (by its own name) and the database, host or file it connects to, if any: the
    /// running fsd's index has none.
    pub fn target(&self) -> String {
        let driver = db::shown_name(&self.driver);
        match self.what() {
            "" => driver.to_string(),
            what => format!("{driver} · {what}"),
        }
    }

    /// The database, host or file it connects to.
    fn what(&self) -> &str {
        let get = |k: &str| {
            self.fields
                .iter()
                .find(|f| f.0 == k)
                .map_or("", |f| f.1.as_str())
        };
        [get("database"), get("host"), get("file"), get("path")]
            .into_iter()
            .find(|v| !v.is_empty())
            .or_else(|| {
                self.fields
                    .iter()
                    .map(|f| f.1.as_str())
                    .find(|v| !v.is_empty())
            })
            .unwrap_or("")
    }
}

/// Connects to kept connection `saved` without the form, its password read from the keychain:
/// a tab put back from the last run. The session, and whether it may change things.
pub fn reconnect(
    saved: &Saved,
    mac: Arc<Device>,
) -> Result<(Arc<dyn ferry_core::db::Session>, bool), String> {
    let d = find_driver(&saved.driver)?;
    let fields: HashMap<String, String> = saved.fields.iter().cloned().collect();
    let ssh = (!saved.ssh.is_empty()).then(|| Ssh {
        server: saved.ssh.clone(),
        key_file: None,
        secret: None,
    });
    let (s, allow) = db::connect(
        &*d,
        fields,
        mac,
        true,
        Some(&saved.secret),
        saved.allow,
        ssh,
    )?;
    Ok((Arc::from(s), allow))
}

/// Keeps `new` in `list` as the form keeps one: first, or in place of one to the same database
/// under the same name. Where it went.
pub fn keep_new(list: &mut Vec<Saved>, new: Saved) -> usize {
    keep_in(list, None, new).0
}

/// How many connections are kept; past it, the oldest ones without a name go first.
const KEEP_MAX: usize = 50;

/// Puts `new` in `list`: in place of entry `at` (the one being changed), else in place of one
/// with the same fields and name (an unnamed `new` takes the name of the one it replaces), else
/// first. Returns where it went and the keychain ids no entry uses any more.
fn keep_in(list: &mut Vec<Saved>, at: Option<usize>, mut new: Saved) -> (usize, Vec<String>) {
    let before: Vec<String> = list.iter().map(|s| s.secret.clone()).collect();
    let at = at.filter(|&i| i < list.len());
    let same = list
        .iter()
        .position(|s| s.secret == new.secret && (new.name.trim().is_empty() || s.name == new.name));
    let mut to = match at.or(same) {
        Some(i) => {
            if at.is_none() && new.name.trim().is_empty() {
                new.name = list[i].name.clone();
            }
            list[i] = new;
            i
        }
        None => {
            list.insert(0, new);
            0
        }
    };
    while list.len() > KEEP_MAX {
        let i = list
            .iter()
            .enumerate()
            .rposition(|(i, s)| i != to && s.name.trim().is_empty())
            .unwrap_or(if to == list.len() - 1 {
                0
            } else {
                list.len() - 1
            });
        list.remove(i);
        if i < to {
            to -= 1;
        }
    }
    (to, unused(before, list))
}

/// Which of `ids` no entry of `list` uses.
fn unused(ids: impl IntoIterator<Item = String>, list: &[Saved]) -> Vec<String> {
    let mut v: Vec<String> = ids
        .into_iter()
        .filter(|id| !list.iter().any(|s| &s.secret == id))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Readies `place` for id `new`: the password typed, else the one kept under `old` (the
/// entry being changed, when its fields gave it a new id), else its own, moved there.
fn ready_secret(
    new: &str,
    password: Option<String>,
    old: Option<String>,
    place: Place,
) -> Result<(), String> {
    if let Some(p) = password.filter(|p| !p.is_empty()) {
        return secrets::set(new, &p, place);
    }
    match old.filter(|o| o != new).and_then(|o| secrets::get(&o)) {
        Some(p) => secrets::set(new, &p, place),
        None => secrets::move_to(new, place).map(|_| ()),
    }
}

/// Puts a copy of kept connection `i` after it, named as a copy. False when there's no `i`.
pub fn duplicate_in(list: &mut Vec<Saved>, i: usize) -> bool {
    let Some(mut s) = list.get(i).cloned() else {
        return false;
    };
    s.name = format!("{} (copy)", s.title());
    list.insert(i + 1, s);
    true
}

/// Takes kept connection `i` out of `list`, and forgets its password when no other entry uses
/// it. Its title, when there was one.
pub fn forget_in(list: &mut Vec<Saved>, i: usize, cx: &App) -> Option<String> {
    if i >= list.len() {
        return None;
    }
    let gone = list.remove(i);
    forget_secrets(unused([gone.secret.clone()], list), cx);
    Some(gone.title())
}

/// Forgets the passwords under `ids`, in the background.
fn forget_secrets(ids: Vec<String>, cx: &App) {
    if ids.is_empty() {
        return;
    }
    cx.background_executor()
        .spawn(async move {
            for id in ids {
                let _ = secrets::clear(&id);
            }
        })
        .detach();
}

pub enum ConnectEvent {
    Close,
    /// Connected: show it in the active pane.
    Opened {
        session: Arc<dyn Session>,
        allow: bool,
        title: String,
        /// The driver's name ("ferry-db-postgres", "fsid"…), for laying out its SQL.
        driver: String,
        /// The kept connection it's from, as kept.
        saved: Saved,
    },
    /// The connections kept changed.
    Kept(Vec<Saved>),
}

/// What the form's connection is connected for.
#[derive(Clone, Copy, PartialEq)]
enum Go {
    /// Open it in the active pane, and keep it.
    Connect,
    /// See that it connects, then close it again.
    Test,
}

/// Whether a driver's connection can go through an SSH server: it has a host and a port to reach.
fn tunnels(d: &DriverInfo) -> bool {
    ["host", "port"]
        .iter()
        .all(|k| d.fields.iter().any(|f| f.key == *k))
}

/// A list of the form that's open.
#[derive(Clone, Copy, PartialEq)]
enum Menu {
    /// The connection's types: the drivers.
    Type,
    /// The choices of the driver's field with this index.
    Field(usize),
}

/// The form, read: the driver, the fields to connect with, the password typed, and the entry
/// it makes.
struct Filled {
    info: DriverInfo,
    fields: HashMap<String, String>,
    password: Option<String>,
    saved: Saved,
}

pub struct ConnectView {
    mac: Arc<Device>,
    drivers: Vec<DriverInfo>,
    driver: usize,
    name: Entity<TextField>,
    /// Each field: key, kind, label, and where it's typed.
    fields: Vec<(String, String, String, Entity<TextField>)>,
    ssh: Entity<TextField>,
    /// The SQL scripts' folder typed or chosen; empty for the app's.
    sql_dir: Entity<TextField>,
    /// The list open now, and where.
    menu: Option<(Menu, gpui::Point<gpui::Pixels>)>,
    allow: bool,
    /// Where its password is kept.
    place: Place,
    saved: Vec<Saved>,
    /// The kept connection the form shows, to change: None for a new one.
    editing: Option<usize>,
    exts: Vec<ext::DbExt>,
    note: Option<(String, bool)>,
    busy: bool,
    /// Connect with the kept connection being changed as soon as its driver's form is there.
    connect_soon: bool,
    /// Escape in the name, SSH and scripts boxes closes the dialog.
    _escapes: Vec<Subscription>,
    /// The same for the driver's fields, made again with each driver picked.
    field_escapes: Vec<Subscription>,
}

impl EventEmitter<ConnectEvent> for ConnectView {}

impl ConnectView {
    pub fn new(mac: Arc<Device>, saved: Vec<Saved>, cx: &mut Context<Self>) -> Self {
        let ssh = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Through an SSH server (user@host), if it isn't reachable directly");
            f
        });
        let name = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Optional; else it's listed by what it connects to");
            f
        });
        let sql_dir = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Empty for one made for it in the app's data");
            f
        });
        cx.observe(&sql_dir, |_, _, cx| cx.notify()).detach();
        let _escapes = [&name, &ssh, &sql_dir]
            .into_iter()
            .map(|f| cx.subscribe(f, Self::escape))
            .collect();
        let mut this = ConnectView {
            mac,
            drivers: vec![],
            driver: 0,
            name,
            fields: vec![],
            ssh,
            sql_dir,
            menu: None,
            allow: false,
            place: Place::Keychain,
            saved,
            editing: None,
            exts: vec![],
            connect_soon: false,
            note: None,
            busy: false,
            _escapes,
            field_escapes: vec![],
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
                    let infos: Vec<DriverInfo> = drivers()
                        .into_iter()
                        .chain(ext::drivers())
                        .map(|d| d.info())
                        .collect();
                    (infos, ext::list())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let shown = this.drivers.get(this.driver).cloned();
                this.drivers = infos;
                this.exts = exts;
                this.menu = None;
                // Loaded again (an extension turned on or off): the form being filled in stays.
                if let Some(at) = shown.and_then(|s| this.drivers.iter().position(|d| *d == s)) {
                    this.driver = at;
                    cx.notify();
                    return;
                }
                // The kept connection asked for; else the first server's when there is one, as
                // SQLite files open from the pane.
                let connect = std::mem::take(&mut this.connect_soon);
                if let Some(i) = this.editing.take() {
                    this.edit(i, cx);
                    if this.editing.is_some() {
                        if connect {
                            this.go(Go::Connect, cx);
                        }
                        return;
                    }
                }
                let at = this
                    .drivers
                    .iter()
                    .position(|d| d.fields.iter().any(|f| f.key == "host"))
                    .unwrap_or(0);
                this.pick(at, None, cx);
            });
        })
        .detach();
    }

    /// Shows driver `i`'s form, filled from `from` when given.
    fn pick(&mut self, i: usize, from: Option<&Saved>, cx: &mut Context<Self>) {
        let Some(d) = self.drivers.get(i).cloned() else {
            return;
        };
        self.driver = i;
        self.place = match from {
            Some(s) => secrets::place(&s.secret),
            None => crate::servers::default_place(cx),
        };
        // One in Ferry's file can be seen; the keychain's stays there.
        let seen = from
            .filter(|_| self.place == Place::Ferry)
            .map(|s| s.secret.clone());
        self.fields = d
            .fields
            .iter()
            .map(|f| {
                let start = from
                    .and_then(|s| s.fields.iter().find(|x| x.0 == f.key))
                    .map_or(f.default.clone(), |x| x.1.clone());
                let secret = f.kind == "secret";
                let hint = if secret && from.is_some() {
                    format!("{} (saved; type to change it)", f.label)
                } else {
                    f.label.clone()
                };
                let field = cx.new(|cx| {
                    let mut t = TextField::new(&start, start.len()..start.len(), cx);
                    t.set_hint(hint);
                    if secret {
                        t.set_saved(
                            seen.clone()
                                .map(|id| Box::new(move || secrets::reveal(&id)) as Box<_>),
                        );
                        t.masked()
                    } else {
                        t
                    }
                });
                (f.key.clone(), f.kind.clone(), f.label.clone(), field)
            })
            .collect();
        self.field_escapes = self
            .fields
            .iter()
            .map(|f| cx.subscribe(&f.3, Self::escape))
            .collect();
        if let Some(s) = from {
            let (ssh, name, dir) = (s.ssh.clone(), s.name.clone(), s.sql_dir.clone());
            self.ssh.update(cx, |f, cx| f.set_text(&ssh, cx));
            self.name.update(cx, |f, cx| f.set_text(&name, cx));
            self.sql_dir.update(cx, |f, cx| f.set_text(&dir, cx));
            self.allow = s.allow;
        }
        cx.notify();
    }

    /// Shows kept connection `i` in the form, to change or use.
    fn edit(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(s) = self.saved.get(i).cloned() else {
            return;
        };
        match self.drivers.iter().position(|d| d.name == s.driver) {
            Some(at) => {
                self.editing = Some(i);
                self.note = None;
                self.pick(at, Some(&s), cx);
            }
            None => {
                self.note = Some((
                    format!(
                        "The driver “{}” isn't on. Put it in Ferry's drivers folder and turn it on (Settings > Databases), then open this form again.",
                        s.driver
                    ),
                    true,
                ));
                cx.notify();
            }
        }
    }

    /// Shows kept connection `i` in the form and, when `connect`, connects with it: the
    /// Developer view's connections. Before the drivers are known, once they are.
    pub fn open_saved(&mut self, i: usize, connect: bool, cx: &mut Context<Self>) {
        if self.drivers.is_empty() {
            self.editing = Some(i);
            self.connect_soon = connect;
            return;
        }
        self.edit(i, cx);
        if connect && self.editing == Some(i) {
            self.go(Go::Connect, cx);
        }
    }

    /// The sidebar forgot kept connection `i`: `list` is what's kept now. The form shows a
    /// connection after it as before, and the one forgotten as a new one.
    pub fn forgot(&mut self, i: usize, list: Vec<Saved>, cx: &mut Context<Self>) {
        self.saved = list;
        self.editing = match self.editing {
            Some(e) if e == i => None,
            Some(e) if e > i => Some(e - 1),
            e => e,
        };
        cx.notify();
    }

    /// The form as filled in.
    fn filled(&self, cx: &App) -> Option<Filled> {
        let info = self.drivers.get(self.driver).cloned()?;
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
        let mut kept: Vec<(String, String)> =
            fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        kept.sort();
        let secret = format!(
            "db:{}:{}",
            info.name,
            kept.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(";")
        );
        // Typed for another type, it isn't for one that can't use it.
        let ssh = if tunnels(&info) {
            self.ssh.read(cx).text().trim().to_string()
        } else {
            String::new()
        };
        let saved = Saved {
            name: self.name.read(cx).text().trim().to_string(),
            driver: info.name.clone(),
            fields: kept,
            ssh,
            secret,
            allow: self.allow,
            sql_dir: self.sql_dir.read(cx).text().trim().to_string(),
        };
        Some(Filled {
            info,
            fields,
            password,
            saved,
        })
    }

    /// The keychain id of the entry being changed.
    fn old_secret(&self) -> Option<String> {
        self.editing
            .and_then(|i| self.saved.get(i))
            .map(|s| s.secret.clone())
    }

    /// Keeps `saved` (in place of the entry being changed, if any) and tells the app.
    fn keep(&mut self, saved: Saved, cx: &mut Context<Self>) {
        let (at, gone) = keep_in(&mut self.saved, self.editing, saved);
        self.editing = Some(at);
        cx.emit(ConnectEvent::Kept(self.saved.clone()));
        forget_secrets(gone, cx);
    }

    /// Keeps the form's connection without connecting.
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(f) = self.filled(cx) else {
            return;
        };
        let (id, password, old) = (f.saved.secret.clone(), f.password, self.old_secret());
        let place = self.place;
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { ready_secret(&id, password, old, place) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(()) => {
                        let title = f.saved.title();
                        this.keep(f.saved, cx);
                        this.note = Some((format!("Saved “{title}”."), false));
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Connects with the form's connection: to open it (and keep it), or to test it.
    fn go(&mut self, go: Go, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(Filled {
            info,
            fields,
            password,
            saved,
        }) = self.filled(cx)
        else {
            return;
        };
        let (id, old) = (saved.secret.clone(), self.old_secret());
        let ssh_server = saved.ssh.clone();
        let allow = saved.allow;
        let place = self.place;
        self.busy = true;
        self.note = Some(("Connecting…".into(), false));
        cx.notify();
        let title = saved.title();
        let driver = saved.driver.clone();
        let mac = self.mac.clone();
        cx.spawn(async move |this, cx| {
            let used = id.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    // The password is saved first; the driver reads it from there.
                    ready_secret(&id, password, old, place)?;
                    let d = find_driver(&info.name)?;
                    let ssh = (!ssh_server.is_empty()).then_some(Ssh {
                        server: ssh_server,
                        key_file: None,
                        secret: None,
                    });
                    db::connect(&*d, fields, mac, true, Some(&id), allow, ssh)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match (got, go) {
                    (Ok((s, allow)), Go::Connect) => {
                        this.note = None;
                        this.keep(saved.clone(), cx);
                        cx.emit(ConnectEvent::Opened {
                            session: Arc::from(s),
                            allow,
                            title,
                            driver,
                            saved,
                        });
                    }
                    (Ok((s, _)), Go::Test) => {
                        drop(s);
                        this.note = Some((
                            format!("Connected to “{title}”, and closed it again."),
                            false,
                        ));
                    }
                    (Err(e), _) => this.note = Some((e, true)),
                }
                // A password saved for a test or a failed try, under an id no
                // kept connection has, isn't left there: the form still holds it.
                forget_secrets(unused([used], &this.saved), cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Escape in one of the form's boxes closes the list that's open, else the form.
    fn escape(&mut self, _: Entity<TextField>, ev: &FieldEvent, cx: &mut Context<Self>) {
        if let FieldEvent::Cancel = ev {
            if self.menu.take().is_some() {
                cx.notify();
            } else {
                cx.emit(ConnectEvent::Close);
            }
        }
    }

    /// The driver's field `i` as it describes it.
    fn field_info(&self, i: usize) -> Option<&ferry_core::db::Field> {
        self.drivers.get(self.driver)?.fields.get(i)
    }

    /// The choices of field `i`, when it's picked from a list.
    fn choices(&self, i: usize) -> &[(String, String)] {
        self.field_info(i)
            .filter(|f| f.kind == "choice")
            .map_or(&[], |f| &f.choices)
    }

    /// `i` picked in list `menu`.
    fn picked(&mut self, menu: Menu, i: usize, cx: &mut Context<Self>) {
        match menu {
            // The one shown keeps what's typed.
            Menu::Type if i == self.driver => {}
            Menu::Type => {
                self.note = None;
                self.pick(i, None, cx)
            }
            Menu::Field(at) => {
                let value = self.choices(at).get(i).map(|c| c.0.clone());
                if let (Some(v), Some(f)) = (value, self.fields.get(at)) {
                    f.3.update(cx, |f, cx| f.set_text(&v, cx));
                    cx.notify();
                }
            }
        }
    }

    /// The box that opens list `menu`, showing `value`.
    fn list_box(
        &self,
        id: (&'static str, usize),
        menu: Menu,
        value: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        crate::widgets::dropdown_box(
            id,
            value,
            theme(cx),
            cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                this.menu = Some((menu, ev.position()));
                cx.notify();
            }),
        )
    }

    /// The list that's open.
    fn open_list(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (menu, at) = self.menu?;
        let (options, current): (Vec<SharedString>, usize) = match menu {
            Menu::Type => (
                self.drivers
                    .iter()
                    .map(|d| d.title.clone().into())
                    .collect(),
                self.driver,
            ),
            Menu::Field(i) => {
                let choices = self.choices(i);
                let now = self.fields.get(i)?.3.read(cx).text().to_string();
                (
                    choices.iter().map(|c| c.1.clone().into()).collect(),
                    // None ticked when it's something else.
                    choices
                        .iter()
                        .position(|c| c.0 == now)
                        .unwrap_or(usize::MAX),
                )
            }
        };
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "dbc-menu",
            at,
            options,
            current,
            theme(cx),
            5,
            move |i, _, cx| {
                let _ = me.update(cx, |this, cx| this.picked(menu, i, cx));
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            },
        ))
    }

    /// Asks for a file (or, with `folder`, a folder) and puts its path in `into`.
    fn browse(&mut self, into: Entity<TextField>, folder: bool, cx: &mut Context<Self>) {
        let picked = crate::browse::paths(
            cx,
            gpui::PathPromptOptions {
                files: !folder,
                directories: folder,
                multiple: false,
                prompt: Some("Use".into()),
            },
        );
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(got))) = picked.await else {
                return;
            };
            let Some(path) = got.first().map(|p| ferry_core::platform::app_path(p)) else {
                return;
            };
            let _ = this.update(cx, |_, cx| {
                into.update(cx, |f, cx| f.set_text(&path, cx));
                cx.notify();
            });
        })
        .detach();
    }

    /// The other kept connections whose SQL scripts are in the folder the form's would use.
    fn sharing_scripts(&self, cx: &App) -> Vec<String> {
        let Some(f) = self.filled(cx) else {
            return vec![];
        };
        let dir = f.saved.scripts_dir();
        self.saved
            .iter()
            .enumerate()
            .filter(|(i, s)| Some(*i) != self.editing && s.scripts_dir() == dir)
            .map(|(_, s)| s.title())
            .collect()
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
        let caption = |label: SharedString| div().text_xs().text_color(t.muted).child(label);
        let labelled = |label: SharedString, f: Entity<TextField>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(caption(label))
                .child(f)
        };
        // A box with its Browse button beside it, as tall as the box.
        let me = cx.entity().downgrade();
        let browsed = |id: (&'static str, usize), f: Entity<TextField>, folder: bool| {
            let me = me.clone();
            let into = f.clone();
            div()
                .flex()
                .flex_row()
                .gap_1()
                .child(div().flex_1().min_w_0().child(f))
                .child(crate::widgets::field_button(
                    id,
                    if folder { Icon::Folder } else { Icon::File },
                    if folder {
                        "Browse for a folder…"
                    } else {
                        "Browse for a file…"
                    },
                    t,
                    move |_, _, cx| {
                        let into = into.clone();
                        let _ = me.update(cx, |this, cx| this.browse(into, folder, cx));
                    },
                ))
        };
        let ready = !self.busy && !self.drivers.is_empty();
        let heading = match self.editing.and_then(|i| self.saved.get(i)) {
            Some(s) => s.title(),
            None => "New connection".into(),
        };
        // Tab goes through the name, the driver's fields, the SSH server and the scripts' folder.
        let mut order = vec![self.name.clone()];
        order.extend(
            (self.fields.iter().enumerate())
                .filter(|(i, _)| self.choices(*i).is_empty())
                .map(|(_, f)| f.3.clone()),
        );
        let ssh = self.drivers.get(self.driver).is_some_and(tunnels);
        let reads_only = self
            .drivers
            .get(self.driver)
            .is_some_and(|d| super::driver_reads_only(&d.name));
        if ssh {
            order.push(self.ssh.clone());
        }
        order.push(self.sql_dir.clone());
        let sharing = self.sharing_scripts(cx);
        let form =
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(caption("Type".into()))
                        .child(
                            self.list_box(
                                ("dbc-type", 0),
                                Menu::Type,
                                self.drivers
                                    .get(self.driver)
                                    .map_or("Loading…".into(), |d| d.title.clone()),
                                cx,
                            ),
                        ),
                )
                .child(labelled("Name".into(), self.name.clone()))
                .children(
                    self.fields
                        .iter()
                        .enumerate()
                        .map(|(i, (_, kind, label, f))| {
                            let label: SharedString = label.clone().into();
                            let choices = self.choices(i);
                            if !choices.is_empty() {
                                let now = f.read(cx).text().to_string();
                                let shown = (choices.iter().find(|c| c.0 == now))
                                    .map_or(now.clone(), |c| c.1.clone());
                                div().flex().flex_col().gap_1().child(caption(label)).child(
                                    self.list_box(("dbc-choice", i), Menu::Field(i), shown, cx),
                                )
                            } else if kind == "file" {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(caption(label))
                                    .child(browsed(("dbc-browse", i), f.clone(), false))
                            } else {
                                labelled(label, f.clone())
                            }
                        }),
                )
                .when(self.fields.iter().any(|f| f.1 == "secret"), |d| {
                    let me = cx.entity().downgrade();
                    d.child(crate::servers::place_choice(
                        self.place,
                        t,
                        move |p, _, cx| {
                            let _ = me.update(cx, |this, cx| {
                                this.place = p;
                                cx.notify();
                            });
                        },
                    ))
                })
                .when(ssh, |d| {
                    d.child(labelled("SSH server".into(), self.ssh.clone()))
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(caption("SQL scripts folder".into()))
                        .child(browsed(("dbc-sql-dir", 0), self.sql_dir.clone(), true))
                        .when(!sharing.is_empty(), |d| {
                            d.child(caption(
                                format!(
                                    "Shared with {}.",
                                    sharing
                                        .iter()
                                        .map(|s| format!("“{s}”"))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                )
                                .into(),
                            ))
                        }),
                )
                .when(!reads_only, |d| {
                    d.child(
                        div()
                            .id("dbc-allow")
                            .check_named("Allow changes", self.allow)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(check_box(self.allow, t))
                            .child(
                                "Allow changes (a statement that destroys something is confirmed \
                             first)",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.allow = !this.allow;
                                cx.notify();
                            })),
                    )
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
                            .check_named(e.title.clone().unwrap_or(e.name.clone()), e.on)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(check_box(e.on, t))
                            .child(e.title.clone().unwrap_or(e.name.clone()))
                            .when_some(e.problem.clone(), |d, p| {
                                d.child(div().text_xs().text_color(t.danger).child(p))
                            })
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.turn(name.clone(), !on, cx)),
                            )
                    }))
                });
        // Test, Save and Connect wait for the drivers, and for a connection being made.
        fn dimmed(b: impl IntoElement, ready: bool) -> gpui::Div {
            div().flex_none().when(!ready, |d| d.opacity(0.5)).child(b)
        }
        let buttons = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(dimmed(
                word_button(
                    "dbc-test",
                    Some(Icon::Check),
                    "Test connection",
                    false,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        if ready {
                            this.go(Go::Test, cx)
                        }
                    }),
                ),
                ready,
            ))
            .child(div().flex_1())
            .child(word_button(
                "dbc-cancel",
                None,
                "Cancel",
                false,
                t,
                cx.listener(|_, _, _, cx| cx.emit(ConnectEvent::Close)),
            ))
            .child(dimmed(
                word_button(
                    "dbc-save",
                    Some(Icon::Save),
                    "Save",
                    false,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        if ready {
                            this.save(cx)
                        }
                    }),
                ),
                ready,
            ))
            .child(dimmed(
                word_button(
                    "dbc-connect",
                    Some(Icon::Plug),
                    if self.busy {
                        "Connecting…"
                    } else {
                        "Connect"
                    },
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        if ready {
                            this.go(Go::Connect, cx)
                        }
                    }),
                ),
                ready,
            ));
        let dialog = crate::text_field::tab_between(crate::widgets::dialog_box(t, 600.), order)
            .id("dbc-dialog")
            .role(gpui::Role::Dialog)
            .aria_label("Connect to a database")
            .max_h(px(640.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(icon(Icon::Database, t.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(crate::widgets::dialog_title(heading)),
                    )
                    .child(icon_button(
                        "dbc-close",
                        Icon::Close,
                        "Cancel",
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
                    .wheel_on_axis()
                    .child(form)
                    .scrollbars(),
            )
            .when_some(self.note.clone(), |d, (w, bad)| {
                d.child(
                    div()
                        .text_color(if bad { t.danger } else { t.muted })
                        .child(w),
                )
            })
            .child(buttons);
        div().child(dialog).children(self.open_list(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(name: &str, host: &str) -> Saved {
        Saved {
            name: name.into(),
            driver: "postgres".into(),
            fields: vec![("host".into(), host.into())],
            ssh: String::new(),
            secret: format!("db:postgres:host={host}"),
            allow: false,
            sql_dir: String::new(),
        }
    }

    /// A driver with the fields `(key, kind)`, a choice's being on and off.
    fn driver(name: &str, fields: &[(&str, &str)]) -> DriverInfo {
        DriverInfo {
            name: name.into(),
            title: name.to_uppercase(),
            fields: fields
                .iter()
                .map(|(key, kind)| {
                    let mut f = ferry_core::db::Field::new(key, key, kind, "");
                    if *kind == "choice" {
                        f.choices = vec![("on".into(), "On".into()), ("off".into(), "Off".into())];
                    }
                    f
                })
                .collect(),
        }
    }

    /// The form for `saved`, its drivers a server's ("pg") and a file's ("file").
    fn form(
        saved: Vec<Saved>,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<ConnectView>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        let (view, cx) = cx.add_window_view(|_, cx| {
            ConnectView::new(
                Arc::new(Device::new(Box::new(ferry_core::local::Local))),
                saved,
                cx,
            )
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.drivers = vec![
                driver(
                    "pg",
                    &[("host", "text"), ("port", "number"), ("tls", "choice")],
                ),
                driver("file", &[("path", "file")]),
            ];
            v.pick(0, None, cx);
        });
        cx.run_until_parked();
        (view, cx)
    }

    #[gpui::test]
    fn the_type_and_choices_are_picked_from_lists(cx: &mut gpui::TestAppContext) {
        let (view, cx) = form(vec![], cx);
        view.update(cx, |v, cx| {
            v.fields[0].3.update(cx, |f, cx| f.set_text("db1", cx));
            v.ssh.update(cx, |f, cx| f.set_text("me@nas", cx));
            v.picked(Menu::Field(2), 1, cx);
            // The type shown, picked again, keeps what's typed.
            v.picked(Menu::Type, 0, cx);
            let f = v.filled(cx).unwrap();
            assert_eq!((&*f.fields["host"], &*f.fields["tls"]), ("db1", "off"));
            assert_eq!(f.saved.ssh, "me@nas");
            // Another type has its own fields, and a file isn't reached through SSH.
            v.picked(Menu::Type, 1, cx);
            let f = v.filled(cx).unwrap();
            assert_eq!(f.info.name, "file");
            assert_eq!(f.fields.keys().collect::<Vec<_>>(), ["path"]);
            assert_eq!(f.saved.ssh, "");
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("icon-Browse for a file…").is_some());
    }

    #[gpui::test]
    fn escape_closes_the_open_list_first(cx: &mut gpui::TestAppContext) {
        let (view, cx) = form(vec![], cx);
        let closed = std::rc::Rc::new(std::cell::Cell::new(0));
        let n = closed.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, ev: &ConnectEvent, _| {
                if matches!(ev, ConnectEvent::Close) {
                    n.set(n.get() + 1);
                }
            })
        });
        let escape = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, cx| {
                let name = v.name.clone();
                v.escape(name, &FieldEvent::Cancel, cx)
            });
            cx.run_until_parked();
        };
        view.update(cx, |v, cx| {
            v.menu = Some((Menu::Type, Default::default()));
            cx.notify();
        });
        cx.run_until_parked();
        escape(cx);
        assert!(view.read_with(cx, |v, _| v.menu.is_none()));
        assert_eq!(closed.get(), 0);
        escape(cx);
        assert_eq!(closed.get(), 1);
    }

    #[gpui::test]
    fn loading_the_drivers_again_keeps_the_form(cx: &mut gpui::TestAppContext) {
        let (view, cx) = form(vec![], cx);
        view.update(cx, |v, cx| {
            // One of the app's own, there after loading again.
            v.drivers = drivers().into_iter().map(|d| d.info()).collect();
            v.pick(0, None, cx);
            v.fields[0].3.update(cx, |f, cx| f.set_text("/typed", cx));
            v.load(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |v, cx| {
            assert_eq!(v.fields[0].3.read(cx).text(), "/typed")
        });
        // A kept one whose driver went isn't shown as another driver's.
        view.update(cx, |v, cx| {
            v.saved = vec![Saved {
                driver: "gone".into(),
                ..conn("x", "h")
            }];
            v.drivers = vec![driver("gone", &[("host", "text")])];
            v.edit(0, cx);
            assert_eq!(v.editing, Some(0));
            v.load(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            assert_eq!(v.editing, None);
            assert!(v.note.as_ref().unwrap().0.contains("isn't on"));
        });
    }

    #[test]
    fn connections_kept_before_find_their_driver() {
        let read = |driver: &str| -> Saved {
            serde_json::from_str(&format!(
                r#"{{"driver":"{driver}","fields":[["host","a"]],"secret":"db:{driver}:host=a"}}"#
            ))
            .unwrap()
        };
        let pg = read("postgres");
        assert_eq!(pg.driver, "ferry-db-postgres");
        // Its password and its scripts' folder are where they were.
        assert_eq!(pg.secret, "db:postgres:host=a");
        assert_eq!(pg.title(), "postgres · a");
        assert_eq!(read("ferry-db-fsid").driver, "fsid");
        // A file list has a type of its own now.
        for (path, driver) in [("/a/Old.EFU", "efu"), ("/a/index.fsid", "fsid")] {
            let kept: Saved = serde_json::from_str(&format!(
                r#"{{"driver":"fsid","fields":[["path","{path}"]],"secret":""}}"#
            ))
            .unwrap();
            assert_eq!(kept.driver, driver);
        }
        assert_eq!(read("ferry-db-mysql").driver, "ferry-db-mysql");
        assert_eq!(read("sqlite").driver, "sqlite");
    }

    #[test]
    fn a_new_connection_goes_first_and_one_already_kept_stays_put() {
        let mut list = vec![conn("Work", "a"), conn("", "b")];
        let (at, gone) = keep_in(&mut list, None, conn("", "c"));
        assert_eq!((at, gone.len()), (0, 0));
        assert_eq!(list.len(), 3);
        // The same fields again, unnamed: it's the one kept, and keeps its name.
        let (at, _) = keep_in(&mut list, None, conn("", "a"));
        assert_eq!(at, 1);
        assert_eq!(list.len(), 3);
        assert_eq!(list[1].name, "Work");
    }

    #[test]
    fn a_change_replaces_its_entry_and_frees_the_old_password() {
        let mut list = vec![conn("Work", "a"), conn("", "b")];
        let (at, gone) = keep_in(&mut list, Some(0), conn("Work", "z"));
        assert_eq!(at, 0);
        assert_eq!(list[0].secret, "db:postgres:host=z");
        assert_eq!(gone, vec!["db:postgres:host=a".to_string()]);
        // A duplicate shares its password until it changes: that one isn't freed.
        let mut list = vec![conn("Work", "a"), conn("Work (copy)", "a")];
        let (_, gone) = keep_in(&mut list, Some(1), conn("Home", "h"));
        assert!(gone.is_empty());
    }

    #[test]
    fn past_the_most_kept_the_oldest_unnamed_go_first() {
        let mut list: Vec<Saved> = (0..KEEP_MAX).map(|i| conn("", &i.to_string())).collect();
        list[KEEP_MAX - 1].name = "Named".into();
        let (at, gone) = keep_in(&mut list, None, conn("", "new"));
        assert_eq!(at, 0);
        assert_eq!(list.len(), KEEP_MAX);
        assert_eq!(list[KEEP_MAX - 1].name, "Named");
        assert_eq!(gone, vec![format!("db:postgres:host={}", KEEP_MAX - 2)]);
    }

    #[test]
    fn a_file_open_is_kept_as_the_form_keeps_it() {
        let a = Saved::for_file("notes.db", "sqlite", "/C:/d/notes.db", true, "/C:/sql");
        assert_eq!(a.title(), "notes.db");
        assert_eq!(a.target(), "sqlite · /C:/d/notes.db");
        assert_eq!(a.scripts_dir(), "/C:/sql");
        let mut list = vec![conn("Work", "a")];
        assert_eq!(keep_new(&mut list, a.clone()), 0);
        // The same file again replaces it rather than listing it twice.
        assert_eq!(keep_new(&mut list, a.clone()), 0);
        assert_eq!(list, [a, conn("Work", "a")]);
    }

    #[test]
    fn a_name_is_the_title_else_what_it_connects_to() {
        assert_eq!(conn("Work", "a").title(), "Work");
        assert_eq!(conn("  ", "a").title(), "postgres · a");
        // Kept before names: still read.
        let old: Saved =
            serde_json::from_str(r#"{"driver":"sqlite","fields":[["file","/x.db"]],"secret":"s"}"#)
                .unwrap();
        assert_eq!(old.title(), "sqlite · /x.db");
        assert!(!old.allow);
    }

    #[test]
    fn one_that_connects_to_nothing_named_is_called_by_its_driver() {
        let mut live = conn("", "");
        live.driver = "fsd_live".into();
        live.fields.clear();
        assert_eq!(live.title(), "fsd_live");
        // Its scripts stay in the folder they were in.
        let dir = ferry_core::db::script::dir_for("fsd_live · ");
        assert_eq!(live.scripts_dir(), dir);
    }

    #[test]
    fn the_scripts_are_in_the_folder_picked_else_the_apps_for_the_title() {
        let mut c = conn("Work", "a");
        assert_eq!(c.scripts_dir(), ferry_core::db::script::dir_for("Work"));
        c.sql_dir = " /Users/me/sql ".into();
        assert_eq!(c.scripts_dir(), "/Users/me/sql");
        // Kept before the folder: the app's, as before.
        let old: Saved =
            serde_json::from_str(r#"{"driver":"sqlite","fields":[["file","/x.db"]],"secret":"s"}"#)
                .unwrap();
        assert_eq!(old.scripts_dir(), ferry_core::db::script::dir_for("x.db"));
        // An unnamed one's folder keeps the name it had when its driver was shown by its program.
        let mut my = conn("", "h");
        my.driver = "ferry-db-mysql".into();
        assert_eq!(my.title(), "mysql · h");
        assert_eq!(
            my.scripts_dir(),
            ferry_core::db::script::dir_for("ferry-db-mysql · h")
        );
        assert_eq!(
            conn("", "h").scripts_dir(),
            ferry_core::db::script::dir_for("postgres · h")
        );
    }

    #[test]
    fn a_duplicate_goes_after_its_original_named_as_a_copy() {
        let mut list = vec![conn("Work", "a"), conn("", "b")];
        assert!(duplicate_in(&mut list, 1));
        assert_eq!(list.len(), 3);
        assert_eq!(list[2].name, "postgres · b (copy)");
        assert_eq!(list[2].secret, list[1].secret);
        assert!(!duplicate_in(&mut list, 9));
        assert_eq!(list.len(), 3);
    }
}
