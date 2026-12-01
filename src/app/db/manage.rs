//! The dialog that manages the Databases view's connections, laid out as Settings >
//! Connections: a filter with + for a new connection of any kind (its form under the filter),
//! then each one's name, where it is and whether it's open, with buttons to connect or
//! disconnect, rename, change (its form under its row), copy, move up or down, keep, and remove
//! it.

use super::*;
use conn::ConnForm;

impl Db {
    /// Renames connection `key`. An empty name gives it its file's name, or one made from its
    /// fields.
    fn rename(self, key: u32, title: &str) {
        let typed = title.trim().to_string();
        self.conns.update(|cs| {
            if let Some(c) = cs.iter_mut().find(|c| c.key == key) {
                c.title = if !typed.is_empty() {
                    typed
                } else if let Some(p) = c.fields.get("path") {
                    base(p)
                } else {
                    conn::auto_title(&c.fields)
                };
            }
        });
        self.save();
    }

    /// Moves connection `key` one place up (`up`) or down in the list.
    fn shift(self, key: u32, up: bool) {
        self.conns.update(|cs| {
            let Some(i) = cs.iter().position(|c| c.key == key) else {
                return;
            };
            let j = if up { i.checked_sub(1) } else { Some(i + 1) };
            if let Some(j) = j.filter(|&j| j < cs.len()) {
                cs.swap(i, j);
            }
        });
        self.save();
    }

    /// Opens the form on a copy of connection `key`, to be changed and saved as a
    /// new one. The password isn't copied: it's typed again.
    fn duplicate(self, key: u32) {
        if let Some(mut c) = self.conn(key) {
            c.key = 0;
            c.secret = false;
            c.saved = true;
            c.title = format!("{} (copy)", c.title);
            self.editing.set(Some(c));
        }
    }
}

/// The dialog, shown while `Db::managing` is set.
#[component]
pub(super) fn ManageDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let db = ctx.db;
    db.load_drivers();
    let query = RwSignal::new(String::new());
    // The connection being renamed, and the one asked about before removing.
    let renaming = RwSignal::new(None::<u32>);
    let removing = RwSignal::new(None::<u32>);
    // Why something wasn't done, shown at the foot.
    let note = RwSignal::new(None::<String>);
    let close = move || {
        db.editing.set(None);
        db.managing.set(false);
    };
    // Escape closes the open form first, then the dialog.
    let escape = move || {
        if db.editing.with_untracked(Option::is_some) {
            db.editing.set(None)
        } else {
            close()
        }
    };
    let dialog = NodeRef::<leptos::html::Div>::new();
    // Focused, so Escape closes it.
    Effect::new(move |_| {
        if let Some(d) = dialog.get() {
            let _ = d.focus();
        }
    });
    let driver_title = move |name: &str| {
        db.drivers
            .with(|d| match d {
                Some(Ok(ds)) => ds.iter().find(|d| d.name == name).map(|d| d.title.clone()),
                _ => None,
            })
            .unwrap_or_else(|| name.to_string())
    };
    let shown = Memo::new(move |_| {
        let q = query.get().trim().to_lowercase();
        db.conns.with(|cs| {
            cs.iter()
                .filter(|c| {
                    q.is_empty()
                        || format!("{} {} {}", c.title, place(c), c.driver)
                            .to_lowercase()
                            .contains(&q)
                })
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let count = Memo::new(move |_| db.conns.with(Vec::len));
    let adding = Memo::new(move |_| db.editing.with(|e| e.as_ref().is_some_and(|c| c.key == 0)));
    let any_live = Memo::new(move |_| db.live.with(|l| !l.is_empty()));
    let disconnect_all = move |_| {
        note.set(None);
        if db.unsaved(|_| true) {
            note.set(Some(UNSAVED.into()));
            return;
        }
        let keys: Vec<u32> = db.live.with_untracked(|l| l.keys().copied().collect());
        for k in keys {
            db.disconnect(k);
        }
    };
    let row = move |c: DbConn| {
        let key = c.key;
        let server = !c.fields.contains_key("path");
        let editable = conn::editable(&c);
        let saved = c.saved;
        let open = Memo::new(move |_| db.editing.with(|e| e.as_ref().map(|c| c.key)) == Some(key));
        let title = c.title.clone();
        let live = Memo::new(move |_| db.live.with(|l| l.contains_key(&key)));
        let opening = Memo::new(move |_| db.opening.with(|o| o.contains(&key)));
        let error = Memo::new(move |_| db.errors.with(|e| e.get(&key).cloned()));
        let first = Memo::new(move |_| db.conns.with(|cs| cs.first().map(|c| c.key) == Some(key)));
        let last = Memo::new(move |_| db.conns.with(|cs| cs.last().map(|c| c.key) == Some(key)));
        let mut about = vec![place(&c)];
        if !c.ssh.is_empty() {
            let hop = crate::app::servers::stored_conns()
                .into_iter()
                .find(|s| s.id == c.ssh)
                .map_or_else(|| "a removed SSH connection".to_string(), |s| s.name());
            about.push(format!("through {hop}"));
        }
        if c.allow_changes {
            about.push("changes allowed".into());
        }
        if !saved {
            about.push("for this session only".into());
        }
        let about = about.join(" · ");
        let state = move || {
            if opening.get() {
                "Connecting…".to_string()
            } else if live.get() {
                "Open".to_string()
            } else if error.with(Option::is_some) {
                "Couldn't connect".to_string()
            } else {
                "Closed".to_string()
            }
        };
        let badge = driver_title(&c.driver);
        let name_view = {
            let title = title.clone();
            move || {
                if renaming.get() == Some(key) {
                    let start = title.clone();
                    let input = NodeRef::<leptos::html::Input>::new();
                    Effect::new(move |_| {
                        if let Some(i) = input.get() {
                            let _ = i.focus();
                            i.select();
                        }
                    });
                    let done = move |v: Option<String>| {
                        // Only once: Enter, then the blur it causes.
                        if renaming.get_untracked() != Some(key) {
                            return;
                        }
                        if let Some(v) = v {
                            db.rename(key, &v);
                        }
                        renaming.set(None);
                    };
                    view! {
                        <input
                            node_ref=input
                            class="db-rename"
                            type="text"
                            spellcheck="false"
                            autocomplete="off"
                            aria-label="Name"
                            prop:value=start
                            on:keydown=move |e| match e.key().as_str() {
                                "Enter" => done(Some(event_target_value(&e))),
                                "Escape" => {
                                    e.stop_propagation();
                                    done(None)
                                }
                                _ => {}
                            }
                            on:blur=move |e| done(Some(event_target_value(&e)))
                        />
                    }
                    .into_any()
                } else {
                    view! { <b>{title.clone()}</b> }.into_any()
                }
            }
        };
        let remove = move |_| {
            note.set(None);
            if db.unsaved(|t| t.conn == key) {
                note.set(Some(UNSAVED.into()));
                removing.set(None);
                return;
            }
            removing.set(None);
            db.forget(key);
        };
        let ask = {
            let title = title.clone();
            move || {
                let gone = if server {
                    format!(
                        "Remove {title}? Its tabs close, and its saved password is deleted from the keychain. The database itself isn't touched."
                    )
                } else {
                    format!(
                        "Remove {title} from the list? Its tabs close. The file itself isn't touched."
                    )
                };
                view! {
                    <div class="db-ask">
                        <span class="hint flush">{gone}</span>
                        <button class="btn" on:click=move |_| removing.set(None)>
                            "Cancel"
                        </button>
                        <button class="btn danger solid" on:click=remove>
                            {ico(Icon::Trash)}
                            "Remove"
                        </button>
                    </div>
                }
            }
        };
        view! {
            <div class="conn-row db-manage-row">
                <span
                    class="dot"
                    class:on=move || live.get()
                    class:bad=move || !live.get() && error.with(Option::is_some)
                    aria-hidden="true"
                ></span>
                <div class="what">
                    <span class="address">
                        <span class="badge">{badge}</span>
                        {name_view}
                        {move || opening.get().then(|| view! { <span class="spin"></span> })}
                    </span>
                    <span class="about">{state}" · "{about}</span>
                    {move || error.get().map(|e| view! { <span class="about bad">{e}</span> })}
                </div>
                <div class="db-manage-btns">
                    {move || {
                        if live.get() {
                            view! {
                                <button
                                    class="btn icon-only"
                                    title="Disconnect (its tabs close)"
                                    aria-label="Disconnect"
                                    on:click=move |_| {
                                        note.set(None);
                                        if db.unsaved(|t| t.conn == key) {
                                            note.set(Some(UNSAVED.into()));
                                        } else {
                                            db.disconnect(key);
                                        }
                                    }
                                >
                                    {ico(Icon::Unplug)}
                                </button>
                            }
                                .into_any()
                        } else {
                            view! {
                                <button
                                    class="btn icon-only"
                                    title="Connect"
                                    aria-label="Connect"
                                    disabled=move || opening.get()
                                    on:click=move |_| db.connect(key)
                                >
                                    {ico(Icon::Plug)}
                                </button>
                            }
                                .into_any()
                        }
                    }}
                    <button
                        class="btn icon-only"
                        title="Rename"
                        aria-label="Rename"
                        on:click=move |_| renaming.set(Some(key))
                    >
                        {ico(Icon::Rename)}
                    </button>
                    {editable
                        .then(|| {
                            view! {
                                <button
                                    class="btn icon-only"
                                    class:active=move || open.get()
                                    title="Change the connection"
                                    aria-label="Change the connection"
                                    aria-expanded=move || open.get().to_string()
                                    on:click=move |_| {
                                        if open.get_untracked() {
                                            db.editing.set(None)
                                        } else {
                                            db.edit(key)
                                        }
                                    }
                                >
                                    {ico(Icon::Edit)}
                                </button>
                            }
                        })}
                    {server
                        .then(|| {
                            view! {
                                <button
                                    class="btn icon-only"
                                    title="Make a copy to change (the password is typed again)"
                                    aria-label="Copy the connection"
                                    on:click=move |_| db.duplicate(key)
                                >
                                    {ico(Icon::Copy)}
                                </button>
                            }
                        })}
                    {(!saved)
                        .then(|| {
                            view! {
                                <button
                                    class="btn icon-only"
                                    title="Keep in the list"
                                    aria-label="Keep in the list"
                                    on:click=move |_| db.pin(key)
                                >
                                    {ico(Icon::Pin)}
                                </button>
                            }
                        })}
                    <button
                        class="btn icon-only"
                        title="Move up"
                        aria-label="Move up"
                        disabled=move || first.get()
                        on:click=move |_| db.shift(key, true)
                    >
                        {ico(Icon::PrevMatch)}
                    </button>
                    <button
                        class="btn icon-only"
                        title="Move down"
                        aria-label="Move down"
                        disabled=move || last.get()
                        on:click=move |_| db.shift(key, false)
                    >
                        {ico(Icon::NextMatch)}
                    </button>
                    <button
                        class="btn icon-only danger"
                        title="Remove from the list"
                        aria-label="Remove"
                        on:click=move |_| removing.set(Some(key))
                    >
                        {ico(Icon::Trash)}
                    </button>
                </div>
            </div>
            {move || (removing.get() == Some(key)).then(ask.clone())}
            {move || open.get().then(|| view! { <ConnForm /> })}
        }
    };
    view! {
        <div class="overlay" on:click=move |_| close()>
            <div
                class="dialog db-manage"
                node_ref=dialog
                tabindex="-1"
                role="dialog"
                aria-label="Database connections"
                on:click=|e| e.stop_propagation()
                on:keydown=move |e| {
                    if e.key() == "Escape" {
                        escape()
                    }
                }
            >
                <h2>"Database connections"</h2>
                <div class="conn-filter">
                    <input
                        type="search"
                        spellcheck="false"
                        autocomplete="off"
                        placeholder="Find by name, server or file"
                        aria-label="Find a connection"
                        prop:value=move || query.get()
                        on:input=move |e| query.set(event_target_value(&e))
                    />
                    <button
                        class="btn icon-only"
                        class:active=move || adding.get()
                        title="Add a connection: an SQLite file or a database server"
                        aria-label="Add a connection"
                        aria-expanded=move || adding.get().to_string()
                        on:click=move |_| {
                            if adding.get_untracked() { db.editing.set(None) } else { db.add_new() }
                        }
                    >
                        {ico(Icon::Plus)}
                    </button>
                </div>
                {move || adding.get().then(|| view! { <ConnForm /> })}
                <div class="conn-list">
                    {move || { shown.get().into_iter().map(row).collect_view() }}
                </div>
                {move || {
                    shown
                        .with(Vec::is_empty)
                        .then(|| {
                            if count.get() == 0 {
                                view! {
                                    <p class="hint flush">
                                        "No connections yet. Add an SQLite file or a database server with +."
                                    </p>
                                }
                            } else {
                                view! { <p class="hint flush">"No connection matches."</p> }
                            }
                        })
                }}
                {move || note.get().map(|n| view! { <p class="error">{n}</p> })}
                <div class="actions">
                    <button
                        class="btn icon-only"
                        title="Disconnect them all (their tabs close)"
                        aria-label="Disconnect all"
                        disabled=move || !any_live.get()
                        on:click=disconnect_all
                    >
                        {ico(Icon::Unplug)}
                    </button>
                    <span class="grow"></span>
                    <button
                        class="btn icon-only"
                        title="Close"
                        aria-label="Close"
                        on:click=move |_| close()
                    >
                        {ico(Icon::Close)}
                    </button>
                </div>
            </div>
        </div>
    }
}
