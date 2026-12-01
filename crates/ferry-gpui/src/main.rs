//! Ferry's file browser drawn with GPUI in place of the web view: an experiment to see what
//! moving the UI would take and give. The backend is the Tauri app's (`crates/ferry-core`); so far
//! this UI browses the computer's files with it. Phones, servers, previews and everything else
//! are still only the web view's (`src/`, `src-tauri/`). See `docs/gpui.md`.

mod browser;
mod folder;
mod icons;
mod places;
mod theme;

use gpui::{
    actions, px, size, App, AppContext, Application, Bounds, KeyBinding, Menu, MenuItem,
    TitlebarOptions, WindowBounds, WindowOptions,
};

actions!(ferry, [Quit]);

fn main() {
    Application::new()
        .with_assets(icons::Icons)
        .run(|cx: &mut App| {
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([KeyBinding::new("secondary-q", Quit, None)]);
            browser::bind_keys(cx);
            cx.set_menus(vec![Menu {
                name: "Ferry Files".into(),
                items: vec![MenuItem::action("Quit Ferry Files", Quit)],
            }]);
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
                    size(px(1100.), px(720.)),
                    cx,
                ))),
                ..Default::default()
            };
            let state = std::sync::Arc::new(ferry_core::state::AppState::default());
            let opened = cx.open_window(options, move |window, cx| {
                cx.new(|cx| browser::Browser::new(&state, window, cx))
            });
            if let Err(e) = opened {
                eprintln!("Can't open the window: {e}");
                cx.quit();
                return;
            }
            cx.activate(true);
        });
}
