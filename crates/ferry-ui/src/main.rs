//! Ferry, drawn with GPUI. The work is ferry-core's; this crate shows it (`docs/gpui.md`).

// A release build on Windows opens no console window beside its own. (Child programs run
// without one too: `platform::command`, and the terminal's ConPTY.)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod app_icon;
mod ask;
mod backups;
mod batch;
mod books;
mod browse;
mod changes;
mod db;
mod diff_view;
mod drag_out;
mod dupes;
mod editor;
mod epub_peek;
mod file_editor;
mod fitted;
mod folder;
mod hex;
mod icons;
mod import;
mod keys;
mod nearby;
mod offline;
mod palette;
mod pane;
mod pdf;
mod places;
mod player;
mod preview;
mod reach;
mod rules;
mod scripts;
mod scrollbar;
mod servers;
mod settings;
mod space;
mod split;
mod store;
mod sync;
mod terminal;
mod text_field;
mod theme;
mod told;
mod widgets;
mod wifi;

use gpui::{
    App, AppContext, Bounds, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions, actions,
    px, size,
};
use std::sync::Arc;

actions!(ferry, [Quit]);

/// Lets macOS ask a window which element has the focus, as VoiceOver may when it comes to Ferry.
/// GPUI gives the keyboard to a view inside the one AccessKit answers for, so without this the
/// answer is the window itself. Called once: a second call panics, as would GPUI's window class
/// renamed or answering by itself, which the test below finds first.
#[cfg(target_os = "macos")]
fn tell_focus() {
    // SAFETY: the class is GPUI's subclass of NSWindow, made before `main` runs, and AccessKit is
    // linked into the program, so its code stays loaded.
    unsafe { accesskit_macos::add_focus_forwarder_to_window_class("GPUIWindow") };
}

#[cfg(not(target_os = "macos"))]
fn tell_focus() {}

#[cfg(test)]
#[test]
fn gpui_s_windows_can_tell_the_focus() {
    tell_focus();
}

fn main() {
    // Run by ssh to ask for a saved password (an SFTP connection's): it prints it and exits.
    ferry_core::servers::secrets::askpass();
    // `ferry-ui [folder]`: opens that folder of the computer, else the home folder.
    let start = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .and_then(|p| p.canonicalize().ok())
        .filter(|p| p.is_dir())
        .map(|p| ferry_core::platform::app_path(&p));
    let saved = store::load(&store::file());
    // Looked for once, off the UI thread: the first preview of a video or HEIC asks whether
    // ffmpeg is there, and finding out runs it twice and loads its libraries.
    std::thread::spawn(|| {
        ferry_core::preview::media::ffmpeg::tools();
        ferry_core::preview::media::ffmpeg::decode::in_process();
    });
    // The thumbnail and preview caches are cut back to their limits once a run, off the UI
    // thread: it lists every file in them.
    std::thread::spawn(ferry_core::preview::thumbs::trim_caches);
    // Passwords an older Ferry kept in its file as they were. Until it's done they're read from there.
    std::thread::spawn(|| {
        if let Err(e) = ferry_core::servers::secrets::encrypt_old() {
            eprintln!("Couldn't encrypt the passwords saved before: {e}");
        }
    });
    tell_focus();
    let state = Arc::new(ferry_core::state::AppState::default());
    let for_quit = state.clone();
    gpui_platform::application()
        .with_assets(icons::Icons)
        .run(move |cx: &mut App| {
            cx.on_action(|_: &Quit, cx| cx.quit());
            keys::bind_all(&saved.prefs, cx);
            cx.set_menus(vec![
                Menu {
                    name: "Ferry".into(),
                    items: vec![MenuItem::action("Quit Ferry", Quit)],
                    disabled: false,
                },
                Menu {
                    name: "Help".into(),
                    items: vec![MenuItem::action("Keyboard Shortcuts", app::ShowShortcuts)],
                    disabled: false,
                },
            ]);
            // Phones' sessions are closed when the app quits (`AppState::close_all`): an MTP phone
            // stays busy otherwise.
            cx.on_app_quit(move |_| {
                let st = for_quit.clone();
                // `quit` rules run first, while the phones are still open; they're given only a
                // few seconds in all (`rules::QUIT_LIMIT`), as the app waits for them.
                ferry_core::scripts::rules::at_quit(st.pc.clone());
                async move {
                    st.close_all();
                    // Files unpacked from archives opened as folders.
                    let _ = std::fs::remove_dir_all(ferry_core::inside::scratch());
                }
            })
            .detach();
            // The app ends with its window.
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                app_id: Some(app_icon::APP_ID.into()),
                titlebar: Some(TitlebarOptions {
                    title: Some("Ferry".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(800.)),
                    cx,
                ))),
                // One pane's toolbar and filter line, the sidebar and a few rows still fit.
                window_min_size: Some(size(px(680.), px(480.))),
                ..Default::default()
            };
            let st = state.clone();
            let saved_accent = saved.prefs.accent;
            let (start, saved) = (start.clone(), saved.clone());
            let opened = cx.open_window(options, move |window, cx| {
                cx.set_global(saved.prefs.clone());
                cx.set_global(app::look(&saved.prefs, window.appearance()));
                crate::scripts::find_again(cx);
                cx.new(|cx| app::Ferry::new(st, start, saved, window, cx))
            });
            // GPUI opens the window in a task of its own.
            cx.spawn(async move |cx| {
                let opened = opened.await;
                cx.update(|cx| {
                    if let Err(e) = opened {
                        eprintln!("Can't open the window: {e}");
                        cx.quit();
                        return;
                    }
                    app_icon::show(saved_accent);
                    cx.activate(true);
                });
            })
            .detach();
        });
}
