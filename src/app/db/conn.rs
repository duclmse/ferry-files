//! The form that adds or changes a connection, in the connection manager (`manage.rs`), made
//! from the fields its driver asks for (`db_drivers`): an SQLite file, a PostgreSQL server, or an
//! extension's database. A password is saved in the keychain, under `secret_id`, and never read
//! back: the backend takes it from there when connecting.

use super::*;
use crate::api::{DbDriver, DbField};
use crate::app::servers::ConnKind;

/// The keychain entry for connection `key`'s password.
pub(super) fn secret_id(key: u32) -> String {
    format!("db:{key}")
}

/// A name for a connection from its fields: "shop on db.example.com", or a file's name.
pub(super) fn auto_title(fields: &HashMap<String, String>) -> String {
    let get = |k: &str| fields.get(k).map(|v| v.trim()).unwrap_or_default();
    if !get("path").is_empty() {
        return base(get("path"));
    }
    let host = Some(get("host"))
        .filter(|h| !h.is_empty())
        .unwrap_or("localhost");
    let db = Some(get("database"))
        .filter(|d| !d.is_empty())
        .unwrap_or(get("user"));
    if db.is_empty() {
        host.to_string()
    } else {
        format!("{db} on {host}")
    }
}

/// The fields a new connection with driver `d` starts with.
fn defaults(d: &DbDriver) -> HashMap<String, String> {
    d.fields
        .iter()
        .filter(|f| f.kind != "secret" && !f.default.is_empty())
        .map(|f| (f.key.clone(), f.default.clone()))
        .collect()
}

impl Db {
    /// Opens the connection manager on the form for a new connection.
    pub(super) fn add_new(self) {
        self.managing.set(true);
        self.editing.set(Some(DbConn {
            key: 0,
            driver: String::new(),
            title: String::new(),
            fields: HashMap::new(),
            src: "mac".into(),
            saved: true,
            secret: false,
            allow_changes: false,
            ssh: String::new(),
            sql_dir: String::new(),
        }));
    }

    /// Opens the connection manager on connection `key`'s form.
    pub(super) fn edit(self, key: u32) {
        if let Some(c) = self.conn(key) {
            self.managing.set(true);
            self.editing.set(Some(c));
        }
    }

    /// The drivers, read once.
    pub(super) fn load_drivers(self) {
        if self.drivers.with_untracked(Option::is_some) {
            return;
        }
        spawn_local(async move {
            let got = call::<Vec<DbDriver>>("db_drivers", json!({})).await;
            let _ = self.drivers.try_set(Some(got));
        });
    }

    /// Saves `c` (new when its key is 0), with `password` in the keychain when one was typed, and
    /// opens it. Gives back the connection as it now is (with its key), and why it couldn't be
    /// opened: it's saved even so, to be fixed.
    async fn save_conn(self, mut c: DbConn, password: String) -> (DbConn, Result<(), String>) {
        // Saving reconnects, which closes the connection's tabs.
        let key = c.key;
        if key != 0 && self.unsaved(|t| t.conn == key) {
            return (c, Err(UNSAVED.into()));
        }
        if c.key == 0 {
            c.key = self.next_id();
        }
        c.sql_dir = c.sql_dir.trim().to_string();
        let typed = c.title.trim().to_string();
        c.title = if typed.is_empty() {
            auto_title(&c.fields)
        } else {
            typed
        };
        if !password.is_empty() {
            let set = call::<()>(
                "secret_set",
                json!({ "id": secret_id(c.key), "secret": password }),
            )
            .await;
            if let Err(e) = set {
                return (
                    c,
                    Err(format!(
                        "The password couldn't be kept in the keychain: {e}"
                    )),
                );
            }
            c.secret = true;
        }
        let key = c.key;
        // The session opened with the old settings is closed, so it opens with the new.
        self.disconnect(key);
        let kept = c.clone();
        self.conns
            .update(|cs| match cs.iter_mut().find(|x| x.key == key) {
                Some(x) => *x = c,
                None => cs.push(c),
            });
        self.save();
        (kept, self.open_session(key).await)
    }
}

/// Whether a connection with these fields can be changed in the form: a server, or a file on
/// the computer (a phone's is a copy, opened from the files).
pub(super) fn editable(c: &DbConn) -> bool {
    !c.fields.contains_key("path") || c.src == "mac"
}

/// The form, shown while `Db::editing` holds a connection: at the top of the manager for a new
/// one (key 0), under its row for one being changed.
#[component]
pub(super) fn ConnForm() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let db = ctx.db;
    db.load_drivers();
    let editing = db.editing;
    let password = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let trying = RwSignal::new(false);
    let is_new = editing.with_untracked(|e| e.as_ref().is_some_and(|c| c.key == 0));
    let servers = Memo::new(move |_| db.drivers.get());
    // The driver chosen: the first, for a new connection; and its defaults filled in.
    let driver = Memo::new(move |_| {
        let ds = servers.get()?.ok()?;
        let name = editing.with(|e| e.as_ref().map(|c| c.driver.clone()))?;
        ds.iter()
            .find(|d| d.name == name)
            .or_else(|| ds.first())
            .cloned()
    });
    let choose = move |d: &DbDriver| {
        editing.update(|e| {
            if let Some(c) = e {
                if c.driver != d.name {
                    c.driver = d.name.clone();
                    c.fields = defaults(d);
                }
            }
        })
    };
    Effect::new(move |_| {
        if let Some(d) = driver.get() {
            choose(&d)
        }
    });
    let allow = Memo::new(move |_| editing.with(|e| e.as_ref().is_some_and(|c| c.allow_changes)));
    let ssh =
        Memo::new(move |_| editing.with(|e| e.as_ref().map(|c| c.ssh.clone()).unwrap_or_default()));
    // A server behind another can be reached through an SFTP connection's ssh.
    let through = move || {
        let hops = ctx.conns_of(ConnKind::Sftp);
        let chosen = ssh.get_untracked();
        let gone = !chosen.is_empty() && !hops.iter().any(|h| h.id == chosen);
        view! {
            <label class="field">
                <span>"Through SSH"</span>
                <select
                    prop:value=move || ssh.get()
                    on:change=move |e| {
                        let v = event_target_value(&e);
                        editing
                            .update(|x| {
                                if let Some(c) = x {
                                    c.ssh = v;
                                }
                            })
                    }
                >
                    <option value="">"Directly"</option>
                    {hops
                        .into_iter()
                        .map(|h| view! { <option value=h.id.clone()>{h.name()}</option> })
                        .collect_view()}
                    {gone
                        .then(|| {
                            view! { <option value=chosen.clone()>"A removed connection"</option> }
                        })}
                </select>
            </label>
            <p class="hint">
                {move || {
                    if ssh.get().is_empty() {
                        "To reach a server only another computer can, add that computer in Settings > Connections as SFTP, and choose it here."
                    } else {
                        "The server's name and port are as that computer sees them: localhost is the SSH server itself."
                    }
                }}
            </p>
        }
    };
    let close = move || editing.set(None);
    let save = move || {
        let Some(c) = editing.get_untracked() else {
            return;
        };
        if trying.get_untracked() || c.driver.is_empty() {
            return;
        }
        error.set(None);
        trying.set(true);
        let pw = password.get_untracked();
        spawn_local(async move {
            let title_typed = !c.title.trim().is_empty();
            match db.save_conn(c, pw).await {
                (_, Ok(())) => {
                    let _ = editing.try_set(None);
                }
                (mut kept, Err(e)) => {
                    // Saved even so (with its key): saving again changes that one. A name made
                    // from the fields is made again from the fields as they're fixed.
                    if !title_typed {
                        kept.title.clear();
                    }
                    let _ = editing.try_set(Some(kept));
                    let _ = password.try_set(String::new());
                    let _ = error.try_set(Some(e));
                }
            }
            let _ = trying.try_set(false);
        });
    };
    let value = move |key: String| {
        Signal::derive(move || {
            editing.with(|e| {
                e.as_ref()
                    .and_then(|c| c.fields.get(&key).cloned())
                    .unwrap_or_default()
            })
        })
    };
    let put = move |key: String, v: String| {
        editing.update(|e| {
            if let Some(c) = e {
                c.fields.insert(key.clone(), v);
            }
        })
    };
    let enter = move |e: web_sys::KeyboardEvent| {
        if e.key() == "Enter" {
            save()
        }
    };
    let field = move |f: DbField, networked: bool| {
        let key = f.key.clone();
        let label = f.label.clone();
        match f.kind.as_str() {
            "secret" => {
                let hint = move || {
                    if editing.with(|e| e.as_ref().is_some_and(|c| c.secret)) {
                        "Saved. Type a new one to replace it."
                    } else {
                        "Kept in the keychain"
                    }
                };
                view! {
                    <label class="field">
                        <span>{label}</span>
                        <input
                            type="password"
                            autocomplete="new-password"
                            placeholder=hint
                            prop:value=move || password.get()
                            on:input=move |e| password.set(event_target_value(&e))
                            on:keydown=enter
                        />
                    </label>
                }
                .into_any()
            }
            "choice" => {
                let v = value(key.clone());
                view! {
                    <label class="field">
                        <span>{label}</span>
                        <select
                            prop:value=move || v.get()
                            on:change=move |e| put(key.clone(), event_target_value(&e))
                        >
                            {f
                                .choices
                                .iter()
                                .map(|(value, label)| {
                                    view! { <option value=value.clone()>{label.clone()}</option> }
                                })
                                .collect_view()}
                        </select>
                    </label>
                }
                .into_any()
            }
            "file" => {
                let v = value(key.clone());
                let k2 = key.clone();
                // A server's file is its certificate; otherwise it's the database.
                let certificate = networked;
                let pick = move |_| {
                    let k = k2.clone();
                    spawn_local(async move {
                        let got = call::<Option<String>>(
                            "db_pick",
                            json!({ "certificate": certificate }),
                        )
                        .await;
                        match got {
                            Ok(Some(p)) => put(k, p),
                            Ok(None) => {}
                            Err(e) => error.set(Some(e)),
                        }
                    });
                };
                view! {
                    <div class="row2">
                        <label class="field">
                            <span>{label}</span>
                            <input
                                type="text"
                                spellcheck="false"
                                autocomplete="off"
                                placeholder=if certificate {
                                    "Only when the server's isn't from a known authority"
                                } else {
                                    "Choose the database file"
                                }
                                prop:value=move || v.get()
                                on:input=move |e| put(key.clone(), event_target_value(&e))
                                on:keydown=enter
                            />
                        </label>
                        <button class="btn" on:click=pick>
                            "Choose…"
                        </button>
                    </div>
                }
                .into_any()
            }
            kind => {
                let v = value(key.clone());
                let numeric = kind == "number";
                let placeholder = match f.key.as_str() {
                    "database" => "The same as the user when empty".to_string(),
                    _ => f.default.clone(),
                };
                view! {
                    <label class="field" class:port=numeric>
                        <span>{label}</span>
                        <input
                            type="text"
                            inputmode=numeric.then_some("numeric")
                            spellcheck="false"
                            autocomplete="off"
                            autocapitalize="off"
                            placeholder=placeholder
                            prop:value=move || v.get()
                            on:input=move |e| put(key.clone(), event_target_value(&e))
                            on:keydown=enter
                        />
                    </label>
                }
                .into_any()
            }
        }
    };
    let title = Signal::derive(move || {
        editing.with(|e| e.as_ref().map(|c| c.title.clone()).unwrap_or_default())
    });
    let auto = Signal::derive(move || {
        editing.with(|e| {
            e.as_ref()
                .map(|c| auto_title(&c.fields))
                .unwrap_or_default()
        })
    });
    // The folder of SQL scripts: typed, chosen, or made in the app's data; connections can share
    // one.
    let sql_dir = Signal::derive(move || {
        editing.with(|e| e.as_ref().map(|c| c.sql_dir.clone()).unwrap_or_default())
    });
    let set_dir = move |v: String| {
        editing.update(|x| {
            if let Some(c) = x {
                c.sql_dir = v;
            }
        })
    };
    let shared = Memo::new(move |_| {
        let (key, d) = editing.with(|e| {
            e.as_ref()
                .map(|c| (c.key, c.sql_dir.trim().to_string()))
                .unwrap_or_default()
        });
        if d.is_empty() {
            return vec![];
        }
        db.conns.with(|cs| {
            cs.iter()
                .filter(|c| c.key != key && c.sql_dir == d)
                .map(|c| c.title.clone())
                .collect::<Vec<_>>()
        })
    });
    let choose_dir = move |_| {
        spawn_local(async move {
            match call::<Option<String>>("db_pick", json!({ "folder": true })).await {
                Ok(Some(p)) => set_dir(p),
                Ok(None) => {}
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let make_dir = move |_| {
        let name = editing.with_untracked(|e| {
            e.as_ref()
                .map(|c| {
                    let t = c.title.trim();
                    if t.is_empty() {
                        auto_title(&c.fields)
                    } else {
                        t.to_string()
                    }
                })
                .unwrap_or_default()
        });
        spawn_local(async move {
            match call::<String>("db_sql_dir", json!({ "name": name })).await {
                Ok(p) => set_dir(p),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let scripts_field = move || {
        view! {
            <div class="row2">
                <label class="field">
                    <span>"SQL scripts"</span>
                    <input
                        type="text"
                        spellcheck="false"
                        autocomplete="off"
                        placeholder="A folder on the computer"
                        prop:value=move || sql_dir.get()
                        on:input=move |e| set_dir(event_target_value(&e))
                        on:keydown=enter
                    />
                </label>
                <button class="btn" on:click=choose_dir>
                    "Choose…"
                </button>
                <button
                    class="btn icon-only"
                    title="Make a folder for it in Ferry's data"
                    aria-label="Make a folder"
                    on:click=make_dir
                >
                    {ico(Icon::FolderPlus)}
                </button>
            </div>
            <p class="hint">
                {move || {
                    let with = shared.get();
                    if with.is_empty() {
                        "The scripts saved for this connection. Connections can share a folder."
                            .to_string()
                    } else {
                        format!("Shared with {}.", with.join(", "))
                    }
                }}
            </p>
        }
    };
    // The server and port share a row, as in Settings > Connections.
    let form = move || match servers.get() {
        None => view! { <p class="hint">"Reading…"</p> }.into_any(),
        Some(Err(e)) => view! { <p class="error">{e}</p> }.into_any(),
        Some(Ok(ds)) => {
            let Some(d) = driver.get() else {
                return view! { <p class="error">"Ferry has no database drivers."</p> }.into_any();
            };
            let chosen = d.name.clone();
            let networked = d.fields.iter().any(|f| f.key == "host");
            let mut fields = d.fields.clone().into_iter().peekable();
            let mut rows = Vec::new();
            while let Some(f) = fields.next() {
                if f.key == "host" && fields.peek().is_some_and(|p| p.kind == "number") {
                    let port = fields.next().unwrap_or_else(|| f.clone());
                    rows.push(
                        view! { <div class="row2">{field(f, networked)} {field(port, networked)}</div> }.into_any(),
                    );
                } else {
                    rows.push(field(f, networked));
                }
            }
            view! {
                {(ds.len() > 1)
                    .then(|| {
                        let options = ds.clone();
                        view! {
                            <label class="field">
                                <span>"Database"</span>
                                <select
                                    prop:value=chosen.clone()
                                    disabled=!is_new
                                    title=if is_new {
                                        "The kind of database"
                                    } else {
                                        "A connection's kind can't be changed: add a new one"
                                    }
                                    on:change=move |e| {
                                        let v = event_target_value(&e);
                                        if let Some(d) = ds.iter().find(|d| d.name == v) {
                                            choose(d)
                                        }
                                    }
                                >
                                    {options
                                        .into_iter()
                                        .map(|x| {
                                            view! {
                                                <option value=x.name.clone()>{x.title.clone()}</option>
                                            }
                                        })
                                        .collect_view()}
                                </select>
                            </label>
                        }
                    })}
                {rows}
                {networked.then(through)}
                <label class="field">
                    <span>"Name"</span>
                    <input
                        type="text"
                        spellcheck="false"
                        autocomplete="off"
                        placeholder=move || auto.get()
                        prop:value=move || title.get()
                        on:input=move |e| {
                            let v = event_target_value(&e);
                            editing
                                .update(|x| {
                                    if let Some(c) = x {
                                        c.title = v;
                                    }
                                })
                        }
                        on:keydown=enter
                    />
                </label>
                {scripts_field}
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || allow.get()
                        on:change=move |e| {
                            let on = event_target_checked(&e);
                            editing
                                .update(|x| {
                                    if let Some(c) = x {
                                        c.allow_changes = on;
                                    }
                                })
                        }
                    />
                    "Allow changes"
                </label>
                <p class="hint">
                    {move || {
                        match (allow.get(), networked) {
                            (true, true) => {
                                "Ferry may change this database: edited rows, and SQL that writes, which it warns about first. A server keeps no backup for Ferry, so make one yourself before big changes."
                            }
                            (false, true) => {
                                "Ferry connects read-only: it asks the server for read-only transactions and runs nothing that changes the database. For certainty, connect as a user that may only read."
                            }
                            (true, false) => {
                                "Ferry may change this file: edited rows, and SQL that writes, which it warns about first. It backs the file up before changing it."
                            }
                            (false, false) => {
                                "Ferry opens the file read-only, so nothing can change it."
                            }
                        }
                    }}
                </p>
            }
                .into_any()
        }
    };
    view! {
        <div class="conn-form db-conn-form">
            <h3>{if is_new { "New connection" } else { "Change connection" }}</h3>
            {form}
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <div class="buttons">
                <button
                    class="btn icon-only"
                    title="Cancel"
                    aria-label="Cancel"
                    on:click=move |_| close()
                >
                    {ico(Icon::Close)}
                </button>
                <button
                    class="btn primary icon-only"
                    disabled=move || trying.get() || driver.with(Option::is_none)
                    title=move || {
                        if trying.get() {
                            "Connecting…"
                        } else if is_new {
                            "Connect and add it to the list"
                        } else {
                            "Save and connect again"
                        }
                    }
                    aria-label=move || if trying.get() { "Connecting" } else { "Connect" }
                    on:click=move |_| save()
                >
                    {ico(Icon::Check)}
                </button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_is_named_by_its_database_and_server() {
        let f = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<HashMap<_, _>>()
        };
        assert_eq!(
            auto_title(&f(&[("host", "db.example.com"), ("database", "shop")])),
            "shop on db.example.com"
        );
        assert_eq!(
            auto_title(&f(&[("user", "me"), ("database", " ")])),
            "me on localhost"
        );
        assert_eq!(auto_title(&f(&[])), "localhost");
    }
}
