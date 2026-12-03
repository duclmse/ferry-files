//! The icons: the web view's 16×16 line drawings (`src/app/icons.rs`), so both UIs look alike,
//! served to GPUI's SVG renderer by name. GPUI draws an SVG as a mask in the element's text
//! colour.

use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

macro_rules! icons {
    ($($name:ident => $file:literal, $paths:literal;)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Icon { $($name,)* }

        impl Icon {
            const ALL: &'static [Icon] = &[$(Icon::$name,)*];

            pub fn path(self) -> &'static str {
                match self { $(Icon::$name => concat!("icons/", $file, ".svg"),)* }
            }

            fn svg(self) -> &'static str {
                match self {
                    $(Icon::$name => concat!(
                        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">"##,
                        $paths,
                        "</svg>"
                    ),)*
                }
            }
        }
    };
}

icons! {
    Back => "back", r#"<path d="M10 3.5 5.5 8l4.5 4.5"/>"#;
    Forward => "forward", r#"<path d="M6 3.5 10.5 8 6 12.5"/>"#;
    Up => "up", r#"<path d="M8 13V3M3.5 7.5 8 3l4.5 4.5"/>"#;
    Refresh => "refresh", r#"<path d="M13 8a5 5 0 1 1-1.5-3.6"/><path d="M13 2.5v3h-3"/>"#;
    Folder => "folder", r#"<path d="M1.5 12.5v-9a1 1 0 0 1 1-1h3.5l1.5 2h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z"/>"#;
    FolderPlus => "folder-plus", r#"<path d="M1.5 12.5v-9a1 1 0 0 1 1-1h3.5l1.5 2h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z"/><path d="M8 7v4.5M5.75 9.25h4.5"/>"#;
    File => "file", r#"<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3"/>"#;
    FilePlus => "file-plus", r#"<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3M8 7v5M5.5 9.5h5"/>"#;
    FileText => "file-text", r#"<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3M5.5 7.5h5M5.5 9.5h5M5.5 11.5h3"/>"#;
    Drive => "drive", r#"<rect x="1.5" y="5" width="13" height="6" rx="1.5"/><path d="M11 8h.5"/>"#;
    Phone => "phone", r#"<rect x="4" y="1.5" width="8" height="13" rx="1.5"/><path d="M7 12.5h2"/>"#;
    Trash => "trash", r#"<path d="M2.5 4.5h11M6.5 4.5V3h3v1.5M4 4.5l.7 9h6.6l.7-9"/>"#;
    Rename => "rename", r#"<path d="M1.5 5.5h8v5h-8zM12.5 3v10M11 3h3M11 13h3"/>"#;
    Copy => "copy", r#"<rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 5.5v-2a1 1 0 0 0-1-1h-6a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2"/>"#;
    Move => "move", r#"<path d="M2.5 8h10M9 4.5 12.5 8 9 11.5"/>"#;
    Eye => "eye", r#"<path d="M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2"/>"#;
    Split => "split", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M8 2.5v11"/>"#;
    Close => "close", r#"<path d="M4 4l8 8M12 4l-8 8"/>"#;
    Eject => "eject", r#"<path d="M3.5 9.5 8 4.5l4.5 5z"/><path d="M3.5 12.5h9"/>"#;
    Plug => "plug", r#"<path d="M5.5 1.5v3.5M10.5 1.5v3.5M3.5 5h9v2a4.5 4.5 0 0 1-9 0zM8 11.5v3"/>"#;
    Stop => "stop", r#"<rect x="4" y="4" width="8" height="8" rx="1"/>"#;
    Server => "server", r#"<rect x="2" y="2.5" width="12" height="4.5" rx="1"/><rect x="2" y="9" width="12" height="4.5" rx="1"/><path d="M4.5 4.75h.01M4.5 11.25h.01"/>"#;
    Edit => "edit", r#"<path d="M10.5 2.5l3 3-8 8h-3v-3z"/>"#;
    Plus => "plus", r#"<path d="M8 3v10M3 8h10"/>"#;
    Star => "star", r#"<path d="M8 1.8l1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z"/>"#;
    Wrap => "wrap", r#"<path d="M2 4h12M2 8h9.5a2.25 2.25 0 0 1 0 4.5H8"/><path d="M9.5 11 8 12.5 9.5 14M2 12.5h3"/>"#;
    LineNumbers => "line-numbers", r#"<path d="M2.5 3.5l1-.75V6.5M2 9.5h2l-2 3h2M7 4h7M7 8h7M7 12h7"/>"#;
    PopOut => "pop-out", r#"<rect x="1.5" y="3" width="13" height="10" rx="1"/><rect x="8" y="8" width="5" height="3.5"/>"#;
    Subtitles => "subtitles", r#"<rect x="1.5" y="3" width="13" height="10" rx="1.5"/><path d="M4 8.5h3M8.5 8.5h3.5M4 10.5h5.5M11 10.5h1"/>"#;
    FullScreen => "full-screen", r#"<path d="M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10"/>"#;
    Contents => "contents", r#"<path d="M2.5 3.5h11M5.5 6.5h8M5.5 9.5h8M2.5 12.5h11"/>"#;
    ZoomIn => "zoom-in", r#"<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5 14 14M5 7h4M7 5v4"/>"#;
    ZoomOut => "zoom-out", r#"<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5 14 14M5 7h4"/>"#;
    Info => "info", r#"<circle cx="8" cy="8" r="6.5"/><path d="M8 7.5v4M8 5h.01"/>"#;
    Path => "path", r#"<path d="M2.5 13.5 6 2.5M7.5 13.5 11 2.5M12.5 13.5h1"/>"#;
    OpenOut => "open-out", r#"<path d="M9.5 2.5h4v4M13.5 2.5 7.5 8.5M11.5 9.5v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3"/>"#;
    FitWidth => "fit-width", r#"<rect x="1.5" y="3" width="13" height="10" rx="1"/><path d="M4 8h8M5.5 6.5 4 8l1.5 1.5M10.5 6.5 12 8l-1.5 1.5"/>"#;
    FitPage => "fit-page", r#"<rect x="4" y="1.5" width="8" height="13" rx="1"/><path d="M8 4.5v7M6.5 6 8 4.5 9.5 6M6.5 10 8 11.5 9.5 10"/>"#;
    ActualSize => "actual-size", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1"/><path d="M5 6v4M9.5 6v4M7.25 7h.01M7.25 9h.01"/>"#;
    ChevDown => "chev-down", r#"<path d="M3.5 6 8 10.5 12.5 6"/>"#;
    Down => "down", r#"<path d="M8 3v10M3.5 8.5 8 13l4.5-4.5"/>"#;
    Save => "save", r#"<path d="M8 2.5v7.5M5 7l3 3 3-3M2.5 10.5v3h11v-3"/>"#;
    Upload => "upload", r#"<path d="M8 10.5V3M5 6l3-3 3 3M2.5 10.5v3h11v-3"/>"#;
    Restore => "restore", r#"<path d="M5.5 3.5 2.5 6.5l3 3"/><path d="M2.5 6.5h7a4 4 0 0 1 0 8h-3"/>"#;
    Settings => "settings", r#"<path d="M12.73 6.38 14.5 6.87v2.26l-1.77.49-.24.58.91 1.6-1.6 1.6-1.6-.91-.58.24-.49 1.77H6.87l-.49-1.77-.58-.24-1.6.91-1.6-1.6.91-1.6-.24-.58-1.77-.49V6.87l1.77-.49.24-.58-.91-1.6 1.6-1.6 1.6.91.58-.24.49-1.77h2.26l.49 1.77.58.24 1.6-.91 1.6 1.6-.91 1.6z"/><circle cx="8" cy="8" r="2"/>"#;
    History => "history", r#"<path d="M5.5 4h8M5.5 8h8M5.5 12h8M2.5 4h.01M2.5 8h.01M2.5 12h.01"/>"#;
    Search => "search", r#"<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5 14 14"/>"#;
    Terminal => "terminal", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M4.5 6l2 2-2 2M8 10.5h3.5"/>"#;
    Database => "database", r#"<ellipse cx="8" cy="4" rx="5.5" ry="2"/><path d="M2.5 4v8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2V4M2.5 8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2"/>"#;
    Grid => "grid", r#"<rect x="2" y="2" width="5" height="5" rx="1"/><rect x="9" y="2" width="5" height="5" rx="1"/><rect x="2" y="9" width="5" height="5" rx="1"/><rect x="9" y="9" width="5" height="5" rx="1"/>"#;
    Columns => "columns", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M6 2.5v11M10 2.5v11"/>"#;
    TurnLeft => "turn-left", r#"<path d="M3.5 8a4.5 4.5 0 1 0 1.3-3.2"/><path d="M4.5 2v3h3"/>"#;
    TurnRight => "turn-right", r#"<path d="M12.5 8a4.5 4.5 0 1 1-1.3-3.2"/><path d="M11.5 2v3h-3"/>"#;
    Night => "night", r#"<path d="M13.5 9.5A5.75 5.75 0 1 1 6.5 2.5a4.5 4.5 0 0 0 7 7z"/>"#;
    Prev => "prev", r#"<path d="M10 3.5 5.5 8l4.5 4.5"/>"#;
    Next => "next", r#"<path d="M6 3.5 10.5 8 6 12.5"/>"#;
    Check => "check", r#"<path d="M3 8.5 6.5 12 13 4.5"/>"#;
    Play => "play", r#"<path d="M5 3l7.5 5L5 13z"/>"#;
    Pause => "pause", r#"<path d="M5.5 3v10M10.5 3v10"/>"#;
    Quieter => "quieter", r#"<path d="M2 6.5h2.5L8 3.5v9L4.5 9.5H2z"/><path d="M10.5 6.5a2.2 2.2 0 0 1 0 3"/>"#;
    Louder => "louder", r#"<path d="M2 6.5h2.5L8 3.5v9L4.5 9.5H2z"/><path d="M10.5 6.5a2.2 2.2 0 0 1 0 3M12.5 4.5a5.5 5.5 0 0 1 0 7"/>"#;
    Blank => "blank", "";
    Code => "code", r#"<path d="M5.5 4.5 2 8l3.5 3.5M10.5 4.5 14 8l-3.5 3.5M9 3l-2 10"/>"#;
    List => "list", r#"<path d="M5.5 4h8M5.5 8h8M5.5 12h8M2.5 4h.01M2.5 8h.01M2.5 12h.01"/>"#;
}

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(Icon::ALL
            .iter()
            .find(|i| i.path() == path)
            .map(|i| Cow::Borrowed(i.svg().as_bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Icon::ALL
            .iter()
            .map(|i| i.path())
            .filter(|p| p.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}
