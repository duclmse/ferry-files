//! The Tauri app: its commands, the `ferry://` scheme and the window. The backend is ferry-core's
//! (`crates/ferry-core`); the modules of the same names here re-export it and add the commands.

pub mod books;
mod db;
pub use ferry_core::device;
pub mod devices;
mod dupes;
mod files;
#[cfg(feature = "fsd")]
pub use ferry_core::fsd;
mod fsd_service;
pub use ferry_core::idle;
mod import;
pub use ferry_core::local;
pub use ferry_core::migrate;
pub mod platform;
pub mod preview;
mod protocol;
mod safety;
mod scripts;
mod servers;
mod settings;
mod terminal;
mod transfer;
pub use ferry_core::servers::secrets::askpass;

use books::epub::Book;
use device::{DevError, Device, Entry, WriteResult};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, State};

pub use ferry_core::state::{let_go, AppState, Conn};
use tauri_plugin_dialog::DialogExt;

/// Text files bigger than this open as downloads instead of in the editor.
const TEXT_MAX: u64 = 5 * 1024 * 1024;

fn msg(e: DevError) -> String {
    e.to_string()
}

/// Runs device work off the main thread so the window stays responsive (MTP can be slow).
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    migrate::run();
    std::thread::spawn(preview::thumbs::trim_caches);
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(AppState::default())
        .register_asynchronous_uri_scheme_protocol("ferry", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            std::thread::spawn(move || responder.respond(protocol::handle(&app, request)));
        })
        .invoke_handler(tauri::generate_handler![
            preview::player::pop_out,
            preview::ffmpeg::media_stream,
            devices::connect::devices,
            devices::connect::connect,
            devices::connect::disconnect,
            devices::connect::connections,
            devices::connect::info,
            devices::connect::watch_devices,
            devices::wifi::adb_pair,
            devices::wifi::adb_connect,
            devices::wifi::adb_discover,
            files::expand_path,
            files::list,
            files::list_page,
            files::refresh,
            files::read_text,
            files::peek_text,
            files::preview::media_info,
            files::preview::peek_bytes,
            files::preview::subtitles,
            files::preview::subtitle,
            files::preview::zip_list,
            files::preview::pdf_outline,
            files::preview::pdf_info,
            files::preview::pdf_find,
            files::preview::pdf_pages,
            files::preview::pdf_marks,
            files::preview::pdf_text,
            files::preview::open_link,
            files::preview::epub_contents,
            files::preview::epub_peek,
            files::preview::epub_peek_find,
            files::copy_text,
            files::clip_files,
            files::clip_set,
            files::write_text,
            files::colour_text,
            files::mkdir,
            files::remove,
            files::move_to_trash,
            files::remove_forever,
            files::remove_tree,
            files::download,
            files::upload,
            safety::backups,
            safety::restore,
            safety::clear_backups,
            safety::eject,
            files::find::quick_look,
            transfer::transfer,
            transfer::cancel_transfer,
            transfer::compare,
            transfer::compare_marks,
            dupes::duplicates,
            import::import_photos,
            transfer::sync,
            books::library::library,
            books::library::book_info,
            books::library::book_check,
            books::library::book_change,
            books::library::book_shrink,
            files::rename,
            safety::space,
            files::open_file,
            files::find::reveal,
            files::find::show_properties,
            files::find::find_files,
            files::find::find_files_efu,
            settings::app_folders,
            settings::open_folder,
            settings::clear_cache,
            fsd_service::fsd_status,
            fsd_service::fsd_install,
            fsd_service::fsd_uninstall,
            fsd_service::fsd_pick_lists,
            fsd_service::fsd_settings,
            fsd_service::fsd_set_settings,
            fsd_service::fsd_allow,
            scripts::scripts,
            scripts::run_script,
            scripts::stop_script,
            scripts::script_answer,
            scripts::pick_scripts,
            scripts::new_script,
            scripts::script_guide,
            servers::everything::everything_connect,
            servers::everything::everything_find,
            servers::fsd_remote::fsd_connect,
            servers::sftp::sftp_connect,
            servers::webdav::webdav_connect,
            servers::ftp::ftp_connect,
            servers::s3::s3_connect,
            servers::smb::smb_mount,
            servers::smb::smb_mounts,
            servers::smb::smb_unmount,
            servers::secrets::secret_set,
            servers::secrets::secret_clear,
            terminal::term_open,
            terminal::term_write,
            terminal::term_resize,
            terminal::term_close,
            books::editor::epub_open,
            books::editor::epub_chapter,
            books::editor::epub_set_source,
            books::editor::epub_set_body,
            books::editor::epub_set_meta,
            books::editor::epub_cover,
            books::editor::epub_find,
            books::editor::epub_replace,
            books::editor::epub_move,
            books::editor::epub_rename_chapter,
            books::editor::epub_replace_one,
            books::editor::epub_toc_add,
            books::editor::epub_toc_remove,
            books::editor::epub_toc_shift,
            books::editor::epub_toc_rename,
            books::editor::epub_move_chapter,
            books::editor::epub_save,
            books::editor::epub_export,
            books::editor::epub_close,
            db::db_drivers,
            db::ext::db_ext_list,
            db::ext::db_ext_set,
            db::db_connect,
            db::db_disconnect,
            db::db_tree,
            db::db_structure,
            db::db_count,
            db::db_diagram,
            db::db_open,
            db::db_fetch,
            db::db_close,
            db::db_cancel,
            db::db_cell,
            db::db_pick,
            db::db_guard,
            db::db_apply,
            db::db_export,
            db::script::db_format,
            db::script::db_sql_dir,
        ])
        .build(tauri::generate_context!())
        .expect("error while running Ferry Files");
    #[cfg(unix)]
    quit_on_signals(app.handle().clone());
    #[cfg(feature = "fsd")]
    {
        use tauri::Emitter;
        let app = app.handle().clone();
        fsd::follow(move |dirs| {
            let _ = app.emit("folders-changed", dirs);
        });
    }
    app.run(|app, event| match event {
        // The window is made now, once the app runs (not when it's built).
        tauri::RunEvent::Ready => platform::webview_ready(app),
        tauri::RunEvent::Exit => state(app).close_all(),
        _ => {}
    });
}

/// Ctrl+C in the terminal (as with `cargo tauri dev`), `kill`, or the terminal closing quits the
/// way the app's own Quit does, so connected phones are let go of: a process just ended by the
/// signal leaves the phone's MTP session open, and the next connect fails until it's replugged.
/// A second signal ends the app at once, for a phone that won't let go.
#[cfg(unix)]
fn quit_on_signals(app: AppHandle) {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let mut signals = match signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP]) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "Ferry Files: can't catch Ctrl+C ({e}); it will quit without letting go of phones."
            );
            return;
        }
    };
    std::thread::spawn(move || {
        let mut seen = signals.forever();
        if seen.next().is_some() {
            app.exit(0);
        }
        if let Some(sig) = seen.next() {
            std::process::exit(128 + sig);
        }
    });
}

pub fn state(app: &AppHandle) -> tauri::State<'_, AppState> {
    app.state::<AppState>()
}
