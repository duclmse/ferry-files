//! Ferry Files drawn with GPUI in place of the web view. The backend is the Tauri app's
//! (`crates/ferry-core`). So far: the computer's places and disks, phones found on USB and
//! connected, one or two panes of folders with their file commands, copying and moving between
//! them, and a preview. The rest is still only the web view's (`src/`, `src-tauri/`); see
//! `docs/gpui.md`.

mod app;
mod backups;
mod batch;
mod dupes;
mod editor;
mod folder;
mod icons;
mod import;
mod palette;
mod pane;
mod pdf;
mod places;
mod preview;
mod scripts;
mod servers;
mod settings;
mod store;
mod sync;
mod terminal;
mod text_field;
mod theme;
mod widgets;
mod wifi;

use gpui::{
    actions, px, size, App, AppContext, Application, Bounds, KeyBinding, Menu, MenuItem,
    TitlebarOptions, WindowBounds, WindowOptions,
};
use std::sync::Arc;

actions!(ferry, [Quit]);

fn main() {
    // Run by ssh to ask for a saved password (an SFTP connection's): it prints it and exits.
    ferry_core::servers::secrets::askpass();
    // `ferry-gpui [folder]`: opens that folder of the computer, else the home folder.
    let start = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .and_then(|p| p.canonicalize().ok())
        .filter(|p| p.is_dir())
        .map(|p| ferry_core::platform::app_path(&p));
    let saved = store::load(&store::file());
    let state = Arc::new(ferry_core::state::AppState::default());
    let for_quit = state.clone();
    Application::new()
        .with_assets(icons::Icons)
        .run(move |cx: &mut App| {
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([KeyBinding::new("secondary-q", Quit, None)]);
            pane::bind_keys(cx);
            palette::bind_keys(cx);
            terminal::bind_keys(cx);
            app::bind_keys(cx);
            text_field::bind_keys(cx);
            editor::bind_keys(cx);
            cx.set_menus(vec![Menu {
                name: "Ferry Files".into(),
                items: vec![MenuItem::action("Quit Ferry Files", Quit)],
            }]);
            // Phones' sessions are closed when the app quits, as the Tauri app does
            // (`AppState::close_all`): an MTP phone stays busy otherwise.
            cx.on_app_quit(move |_| {
                let st = for_quit.clone();
                async move { st.close_all() }
            })
            .detach();
            // The app ends with its window, as the web view's does on Windows and Linux.
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Ferry Files".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(800.)),
                    cx,
                ))),
                ..Default::default()
            };
            let st = state.clone();
            let (start, saved) = (start.clone(), saved.clone());
            let opened = cx.open_window(options, move |window, cx| {
                cx.set_global(saved.prefs.clone());
                cx.set_global(app::look(&saved.prefs, window.appearance()));
                cx.new(|cx| app::Ferry::new(st, start, saved, window, cx))
            });
            if let Err(e) = opened {
                eprintln!("Can't open the window: {e}");
                cx.quit();
                return;
            }
            cx.activate(true);
        });
}
