//! The Databases view's commands. The drivers and their sessions are ferry-core's (`db`).

pub(crate) mod ext;
pub(crate) mod script;

pub(crate) use ferry_core::db::*;

use crate::{blocking, AppState};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::State;

/// Asks for a database file on the computer (with `certificate`, a CA certificate's file; with
/// `folder`, a folder of SQL scripts), as an app path; None when cancelled.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_pick(
    app: tauri::AppHandle,
    certificate: Option<bool>,
    folder: Option<bool>,
) -> Result<Option<String>> {
    use tauri_plugin_dialog::DialogExt;
    let (what, exts): (&str, &[&str]) = if certificate.unwrap_or(false) {
        ("Certificates", &["pem", "crt", "cer"])
    } else {
        ("SQLite databases", &["sqlite", "sqlite3", "db", "db3"])
    };
    blocking(move || {
        let dialog = app.dialog().file();
        let picked = if folder.unwrap_or(false) {
            dialog.blocking_pick_folder()
        } else {
            dialog
                .add_filter(what, exts)
                .add_filter("All files", &["*"])
                .blocking_pick_file()
        };
        Ok(picked
            .and_then(|f| f.into_path().ok())
            .map(|p| crate::platform::app_path(&p)))
    })
    .await
}

/// The built-in drivers, then the extensions that are on (each is asked its form once).
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_drivers() -> Result<Vec<DriverInfo>> {
    blocking(|| {
        let all = drivers().into_iter().chain(ext::drivers());
        Ok(all.map(|d| d.info()).collect())
    })
    .await
}

/// Opens a session. With `src` other than "mac", a "file" field names a file there: it's copied
/// to the computer first, and the copy is browsed. `secret` names the keychain entry holding the
/// "secret" field (the password), which the view never sends. With `allow`, changes are allowed,
/// except to a copy.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_connect(
    state: State<'_, AppState>,
    driver: String,
    mut fields: HashMap<String, String>,
    src: Option<String>,
    secret: Option<String>,
    allow: Option<bool>,
    ssh: Option<Ssh>,
) -> Result<Connected> {
    // An extension's checks read its file, and its form is asked of it.
    let d = blocking(move || find_driver(&driver)).await?;
    let mac = src.as_deref().is_none_or(|s| s == "mac");
    let dev = state.source(Some(src.as_deref().unwrap_or("mac")))?;
    // A copy's changes would be lost with it, so it isn't changed (see the plan's phase 3 notes).
    let allow = allow.unwrap_or(false) && mac;
    let opts = Opts {
        allow,
        backup: mac.then(|| {
            let dev = dev.clone();
            let b: Backup = Arc::new(
                move |file: &Path, copy: &mut dyn FnMut(&Path) -> Result<()>| {
                    dev.backup_with(&crate::platform::app_path(file), |dest| {
                        copy(dest).map_err(crate::device::DevError::Msg)
                    })
                    .map(|p| crate::platform::app_path(&p))
                    .map_err(|e| e.to_string())
                },
            );
            b
        }),
        via: None,
    };
    let info = d.info();
    let keys = |kind: &str| -> Vec<String> {
        info.fields
            .iter()
            .filter(|f| f.kind == kind)
            .map(|f| f.key.clone())
            .collect()
    };
    let (files, secrets) = (keys("file"), keys("secret"));
    let session = blocking(move || {
        for key in secrets {
            fields.remove(&key);
            if let Some(id) = &secret {
                if let Some(s) = crate::servers::secrets::get(id) {
                    fields.insert(key, s);
                }
            }
        }
        for key in files {
            if let Some(path) = fields.get_mut(&key).filter(|p| !p.trim().is_empty()) {
                let local = crate::files::local_copy(&dev, mac, path)?;
                *path = crate::platform::app_path(&local);
            }
        }
        let Some(ssh) = ssh else {
            return d.connect(&fields, opts);
        };
        // The database's host and port, as the SSH server sees them.
        let field = |k: &str| {
            let typed = fields.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
            let default = info
                .fields
                .iter()
                .find(|f| f.key == k)
                .map(|f| f.default.as_str());
            typed.or(default).map(str::to_string)
        };
        let (Some(host), Some(port)) = (field("host"), field("port")) else {
            return Err(format!("“{}” can't connect through SSH.", info.title));
        };
        let port = port
            .parse::<u16>()
            .map_err(|_| "The port is a number from 1 to 65535.".to_string())?;
        let via = crate::servers::sftp::Address::with_login(&ssh.server, ssh.key_file, ssh.secret)?;
        let t = tunnel::Tunnel::open(&via, &host, port)?;
        // An extension is told the tunnel's end in its fields; Postgres keeps its host for TLS.
        if ext::is_ext(&info.name) {
            fields.insert("host".into(), t.local.ip().to_string());
            fields.insert("port".into(), t.local.port().to_string());
        }
        let opts = Opts {
            via: Some(t.local),
            ..opts
        };
        let s = d.connect(&fields, opts)?;
        Ok(Box::new(tunnel::Tunneled {
            s,
            t: Mutex::new(t),
        }) as Box<dyn Session>)
    })
    .await?;
    let id = state.dbs.add(session, allow);
    Ok(Connected {
        id,
        read_only: !allow,
        copy: !mac,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_disconnect(state: State<'_, AppState>, id: u32) -> Result<()> {
    if let Some(s) = state.dbs.remove(id) {
        s.cancel();
        // The last call using it drops it; this waits for none.
        blocking(move || {
            drop(s);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_tree(
    state: State<'_, AppState>,
    id: u32,
    at: Vec<String>,
) -> Result<Vec<Node>> {
    let s = state.dbs.get(id)?;
    blocking(move || s.tree(&at)).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_structure(
    state: State<'_, AppState>,
    id: u32,
    table: TableRef,
) -> Result<Structure> {
    let s = state.dbs.get(id)?;
    blocking(move || s.structure(&table)).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_diagram(
    state: State<'_, AppState>,
    id: u32,
    schema: String,
) -> Result<Diagram> {
    let s = state.dbs.get(id)?;
    blocking(move || diagram(&*s, &schema)).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_count(state: State<'_, AppState>, id: u32, table: TableRef) -> Result<u64> {
    let s = state.dbs.get(id)?;
    blocking(move || s.count(&table)).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_open(
    state: State<'_, AppState>,
    id: u32,
    query: Query,
    rows: usize,
) -> Result<Opened> {
    let (s, allow) = state.dbs.open(id)?;
    if let Query::Sql {
        sql,
        confirmed: false,
    } = &query
    {
        // A read-only session refuses the change anyway, in its own words.
        let w = guard::warnings(sql);
        if allow && !w.is_empty() {
            return Err(format!("{} Confirm it to run it.", w.join(" ")));
        }
    }
    blocking(move || s.open(query, rows.clamp(1, 5000))).await
}

/// What the SQL would destroy, which needs confirming before `db_open` runs it; None when nothing
/// (or when the session allows no changes).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn db_guard(
    state: State<'_, AppState>,
    id: u32,
    sql: String,
) -> Result<Option<Warning>> {
    let (s, allow) = state.dbs.open(id)?;
    let what = guard::warnings(&sql);
    Ok((allow && !what.is_empty()).then(|| Warning {
        what,
        backup: s.backs_up(),
    }))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_apply(
    state: State<'_, AppState>,
    id: u32,
    cursor: u32,
    edits: Vec<Edit>,
    dry_run: bool,
) -> Result<Applied> {
    let (s, allow) = state.dbs.open(id)?;
    if !allow && !dry_run {
        return Err("This connection is read-only. Allow changes on it first.".into());
    }
    if edits.is_empty() {
        return Err("There are no changes to save.".into());
    }
    blocking(move || s.apply(cursor, edits, dry_run)).await
}

/// What `db_export` wrote.
#[derive(Serialize, Clone, Debug)]
pub(crate) struct Exported {
    pub path: String,
    pub rows: u64,
}

/// Asks where to save, then writes every row of `query` there as `format` (csv, json or sql),
/// through `Device::write_from`, so a file it replaces is backed up. None when cancelled.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_export(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: u32,
    query: Query,
    format: export::Format,
    name: String,
) -> Result<Option<Exported>> {
    use tauri_plugin_dialog::DialogExt;
    let s = state.dbs.get(id)?;
    let dev = state.source(Some("mac"))?;
    blocking(move || {
        let ext = format.ext();
        let clean: String = name
            .chars()
            .map(|c| if "/\\:*?\"<>|".contains(c) { '_' } else { c })
            .collect();
        let Some(to) = app
            .dialog()
            .file()
            .set_file_name(format!("{clean}.{ext}"))
            .add_filter(ext.to_uppercase(), &[ext])
            .blocking_save_file()
            .and_then(|f| f.into_path().ok())
        else {
            return Ok(None);
        };
        let path = crate::platform::app_path(&to);
        let tmp = std::env::temp_dir().join(format!(
            "ferry-export-{}-{}.{ext}",
            std::process::id(),
            EXPORTS.fetch_add(1, Ordering::Relaxed)
        ));
        let done = s.export(query, format, &tmp).and_then(|rows| {
            let now = dev.version(&path).map_err(|e| e.to_string())?;
            dev.write_from(&path, &tmp, now.as_deref(), now.is_none())
                .map_err(|e| e.to_string())?;
            Ok(rows)
        });
        let _ = std::fs::remove_file(&tmp);
        Ok(Some(Exported { path, rows: done? }))
    })
    .await
}

static EXPORTS: AtomicU32 = AtomicU32::new(0);

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_fetch(
    state: State<'_, AppState>,
    id: u32,
    cursor: u32,
    rows: usize,
) -> Result<Page> {
    let s = state.dbs.get(id)?;
    blocking(move || s.fetch(cursor, rows.clamp(1, 5000))).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_close(state: State<'_, AppState>, id: u32, cursor: u32) -> Result<()> {
    if let Ok(s) = state.dbs.get(id) {
        blocking(move || {
            s.close_cursor(cursor);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

/// Stops what the session is doing. Not run in `blocking`: it must not wait behind the work.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn db_cancel(state: State<'_, AppState>, id: u32) {
    if let Ok(s) = state.dbs.get(id) {
        s.cancel();
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_cell(
    state: State<'_, AppState>,
    id: u32,
    cursor: u32,
    row: u64,
    col: usize,
) -> Result<Full> {
    let s = state.dbs.get(id)?;
    blocking(move || s.cell(cursor, row, col)).await
}
