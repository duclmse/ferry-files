//! Settings > Databases: the extension drivers in the app's drivers folder (the backend's
//! `db/ext.rs`). Each is off until it's turned on here, and off again when its file changes.

use super::*;
use crate::api::DbExt;

#[component]
pub(in crate::app) fn DriverSettings() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let list = RwSignal::new(None::<Vec<DbExt>>);
    let error = RwSignal::new(None::<String>);
    let folder = RwSignal::new(String::new());
    let load = move || {
        spawn_local(async move {
            match call::<Vec<DbExt>>("db_ext_list", json!({})).await {
                Ok(l) => {
                    let _ = list.try_set(Some(l));
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                }
            }
        })
    };
    load();
    spawn_local(async move {
        if let Ok(f) = call::<HashMap<String, serde_json::Value>>("app_folders", json!({})).await {
            let path = f
                .get("db-drivers")
                .and_then(|d| d["path"].as_str())
                .unwrap_or_default();
            let path = path.to_string();
            let _ = folder.try_set(path);
        }
    });
    let set = move |name: String, on: bool| {
        error.set(None);
        spawn_local(async move {
            match call::<Vec<DbExt>>("db_ext_set", json!({ "name": name, "on": on })).await {
                Ok(l) => {
                    let _ = list.try_set(Some(l));
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                    load();
                }
            }
            // The Databases view asks for the drivers again.
            let _ = ctx.db.drivers.try_set(None);
        })
    };
    let open = move |_| {
        spawn_local(async move {
            if let Err(e) = call::<()>("open_folder", json!({ "which": "db-drivers" })).await {
                error.set(Some(e));
            }
        })
    };
    let rows = move || match list.get() {
        None => view! { <p class="hint">"Looking…"</p> }.into_any(),
        Some(l) if l.is_empty() => view! {
            <p class="hint">
                "No drivers yet. Put a driver (a program named ferry-db-…) in the folder above."
            </p>
        }
        .into_any(),
        Some(l) => l
            .into_iter()
            .map(|d| {
                let name = d.name.clone();
                let path = crate::os::native_path(&d.path);
                let tip = path.clone();
                let title = d.title.clone().unwrap_or_else(|| d.name.clone());
                view! {
                    <div class="script-place">
                        <label class="check">
                            <input
                                type="checkbox"
                                prop:checked=d.on
                                on:change=move |e| set(name.clone(), event_target_checked(&e))
                            />
                        </label>
                        <span class="path" title=tip>
                            <b>{title}</b>
                            <br />
                            <span class="about">{path}</span>
                            {d
                                .problem
                                .map(|p| {
                                    view! {
                                        <br />
                                        <span class="about error">{p}</span>
                                    }
                                })}
                        </span>
                    </div>
                }
            })
            .collect_view()
            .into_any(),
    };
    view! {
        <p class="hint">
            "A driver lets the Databases view open another kind of database. It runs as a program with your rights, so turn on only drivers you trust. One whose file changes is turned off until you turn it on again."
        </p>
        <div class="script-places">
            <div class="script-place">
                <span class="path" title=move || crate::os::native_path(&folder.get())>
                    <b>"The drivers folder"</b>
                    <br />
                    <span class="about">{move || crate::os::native_path(&folder.get())}</span>
                </span>
                <button
                    class="btn icon-only"
                    title=format!("Open in {}", crate::os::file_manager())
                    aria-label=format!("Open in {}", crate::os::file_manager())
                    on:click=open
                >
                    {ico(Icon::Folder)}
                </button>
                <button
                    class="btn icon-only"
                    title="Look for drivers again"
                    aria-label="Look for drivers again"
                    on:click=move |_| load()
                >
                    {ico(Icon::Refresh)}
                </button>
            </div>
            {rows}
        </div>
        {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
    }
}
