//! The icons: 16×16 line drawings, served to GPUI's SVG renderer by name. GPUI draws an SVG as a
//! mask in the element's text colour.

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
    ArrowUp => "arrow-up", r#"<path d="M8 13V3M3.5 7.5 8 3l4.5 4.5"/>"#;
    Refresh => "refresh", r#"<path d="M13 8a5 5 0 1 1-1.5-3.6"/><path d="M13 2.5v3h-3"/>"#;
    Folder => "folder", r#"<path d="M1.5 12.5v-9a1 1 0 0 1 1-1h3.5l1.5 2h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z"/>"#;
    FolderPlus => "folder-plus", r#"<path d="M1.5 12.5v-9a1 1 0 0 1 1-1h3.5l1.5 2h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z"/><path d="M8 7v4.5M5.75 9.25h4.5"/>"#;
    // The two of a tile in the thumbnails, whose lines stay as thin at that size.
    BigFolder => "big-folder", r#"<path stroke-width=".65" d="M1.5 12.5v-9a1 1 0 0 1 1-1h3.5l1.5 2h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z"/>"#;
    BigFile => "big-file", r#"<path stroke-width=".65" d="M3.5 1.5h6l3 3v10h-9z"/><path stroke-width=".65" d="M9.5 1.5v3h3"/>"#;
    File => "file", r#"<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3"/>"#;
    FilePlus => "file-plus", r#"<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3M8 7.5v5M5.5 10h5"/>"#;
    FileText => "file-text", r#"<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3M5.5 7.5h5M5.5 9.5h5M5.5 11.5h3"/>"#;
    Cloud => "cloud", r#"<path d="M4.5 12.5a3 3 0 0 1-.3-6 4 4 0 0 1 7.6.9 2.6 2.6 0 0 1-.3 5.1z"/>"#;
    Drive => "drive", r#"<rect x="1.5" y="5" width="13" height="6" rx="1.5"/><path d="M11 8h.5"/>"#;
    Phone => "phone", r#"<rect x="4" y="1.5" width="8" height="13" rx="1.5"/><path d="M7 12.5h2"/>"#;
    Trash => "trash", r#"<path d="M2.5 4.5h11M6.5 4.5V3h3v1.5M4 4.5l.7 9h6.6l.7-9"/>"#;
    Rename => "rename", r#"<path d="M1.5 5.5h8v5h-8zM12.5 3v10M11 3h3M11 13h3"/>"#;
    Copy => "copy", r#"<rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 5.5v-2a1 1 0 0 0-1-1h-6a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2"/>"#;
    Cut => "cut", r#"<circle cx="4.5" cy="11.5" r="2"/><circle cx="11.5" cy="11.5" r="2"/><path d="M5.9 10.1 12 2.5M10.1 10.1 4 2.5"/>"#;
    Paste => "paste", r#"<rect x="3" y="2.5" width="10" height="12" rx="1.5"/><rect x="5.75" y="1.5" width="4.5" height="2.5" rx=".75"/><path d="M5.5 7.5h5M5.5 10h3.5"/>"#;
    Move => "move", r#"<path d="M2.5 8h10M9 4.5 12.5 8 9 11.5"/>"#;
    Eye => "eye", r#"<path d="M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2"/>"#;
    EyeOff => "eye-off", r#"<path d="M6.2 3.8A6 6 0 0 1 8 3.5c4 0 6.5 4.5 6.5 4.5a11 11 0 0 1-1.9 2.4M4 5a11 11 0 0 0-2.5 3S4 12.5 8 12.5a6 6 0 0 0 2.7-.65M6.6 6.6a2 2 0 0 0 2.8 2.8M2.5 2.5l11 11"/>"#;
    Split => "split", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M8 2.5v11"/>"#;
    SplitDown => "split-down", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M1.5 8h13"/>"#;
    Grip => "grip", r#"<path d="M6 4h.01M10 4h.01M6 8h.01M10 8h.01M6 12h.01M10 12h.01"/>"#;
    Close => "close", r#"<path d="M4 4l8 8M12 4l-8 8"/>"#;
    Eject => "eject", r#"<path d="M3.5 9.5 8 4.5l4.5 5z"/><path d="M3.5 12.5h9"/>"#;
    Plug => "plug", r#"<path d="M5.5 1.5v3.5M10.5 1.5v3.5M3.5 5h9v2a4.5 4.5 0 0 1-9 0zM8 11.5v3"/>"#;
    Stop => "stop", r#"<rect x="4" y="4" width="8" height="8" rx="1"/>"#;
    Server => "server", r#"<rect x="2" y="2.5" width="12" height="4.5" rx="1"/><rect x="2" y="9" width="12" height="4.5" rx="1"/><path d="M4.5 4.75h.01M4.5 11.25h.01"/>"#;
    Edit => "edit", r#"<path d="M10.5 2.5l3 3-8 8h-3v-3z"/>"#;
    Plus => "plus", r#"<path d="M8 3v10M3 8h10"/>"#;
    Star => "star", r#"<path d="M8 1.8l1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z"/>"#;
    Tag => "tag", r#"<path d="M2.5 3v4.6l6 6 5-5-6-6H3z"/><circle cx="5.3" cy="5.8" r=".7"/>"#;
    Swap => "swap", r#"<path d="M2.5 5.5h11M10.5 2.5l3 3-3 3M13.5 10.5h-11M5.5 7.5l-3 3 3 3"/>"#;
    Wrap => "wrap", r#"<path d="M2 4h12M2 8h9.5a2.25 2.25 0 0 1 0 4.5H8"/><path d="M9.5 11 8 12.5 9.5 14M2 12.5h3"/>"#;
    LineNumbers => "line-numbers", r#"<path d="M2.5 3.5l1-.75V6.5M2 9.5h2l-2 3h2M7 4h7M7 8h7M7 12h7"/>"#;
    PopOut => "pop-out", r#"<rect x="1.5" y="3" width="13" height="10" rx="1"/><rect x="8" y="8" width="5" height="3.5"/>"#;
    Subtitles => "subtitles", r#"<rect x="1.5" y="3" width="13" height="10" rx="1.5"/><path d="M4 8.5h3M8.5 8.5h3.5M4 10.5h5.5M11 10.5h1"/>"#;
    FullScreen => "full-screen", r#"<path d="M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10"/>"#;
    ContentsPlus => "contents-plus", r#"<path d="M2.5 3.5h11M5.5 6.5h8M5.5 9.5h2M2.5 12.5h5M12 9.5v5M9.5 12h5"/>"#;
    Contents => "contents", r#"<path d="M2.5 3.5h11M5.5 6.5h8M5.5 9.5h8M2.5 12.5h11"/>"#;
    ZoomIn => "zoom-in", r#"<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5 14 14M5 7h4M7 5v4"/>"#;
    ZoomOut => "zoom-out", r#"<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5 14 14M5 7h4"/>"#;
    Info => "info", r#"<circle cx="8" cy="8" r="6"/><path d="M8 7.5v4M8 5v.5"/>"#;
    Path => "path", r#"<path d="M2.5 13.5 6 2.5M7.5 13.5 11 2.5M12.5 13.5h1"/>"#;
    OpenOut => "open-out", r#"<path d="M9.5 2.5h4v4M13.5 2.5 7.5 8.5M11.5 9.5v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3"/>"#;
    FitWidth => "fit-width", r#"<rect x="1.5" y="3" width="13" height="10" rx="1"/><path d="M4 8h8M5.5 6.5 4 8l1.5 1.5M10.5 6.5 12 8l-1.5 1.5"/>"#;
    FitPage => "fit-page", r#"<rect x="4" y="1.5" width="8" height="13" rx="1"/><path d="M8 4.5v7M6.5 6 8 4.5 9.5 6M6.5 10 8 11.5 9.5 10"/>"#;
    ActualSize => "actual-size", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1"/><path d="M5 6v4M9.5 6v4M7.25 7h.01M7.25 9h.01"/>"#;
    Down => "down", r#"<path d="M3.5 6 8 10.5 12.5 6"/>"#;
    Up => "up", r#"<path d="M3.5 10 8 5.5 12.5 10"/>"#;
    Left => "left", r#"<path d="M10 3.5 5.5 8l4.5 4.5"/>"#;
    Right => "right", r#"<path d="M6 3.5 10.5 8 6 12.5"/>"#;
    ArrowDown => "arrow-down", r#"<path d="M8 3v10M3.5 8.5 8 13l4.5-4.5"/>"#;
    Save => "save", r#"<path d="M8 2.5v7.5M5 7l3 3 3-3M2.5 10.5v3h11v-3"/>"#;
    Upload => "upload", r#"<path d="M8 10.5V3M5 6l3-3 3 3M2.5 10.5v3h11v-3"/>"#;
    Redo => "redo", r#"<path d="M10.5 3.5l3 3-3 3"/><path d="M13.5 6.5h-7a4 4 0 0 0 0 8h3"/>"#;
    Restore => "restore", r#"<path d="M5.5 3.5 2.5 6.5l3 3"/><path d="M2.5 6.5h7a4 4 0 0 1 0 8h-3"/>"#;
    Settings => "settings", r#"<path d="M12.73 6.38 14.5 6.87v2.26l-1.77.49-.24.58.91 1.6-1.6 1.6-1.6-.91-.58.24-.49 1.77H6.87l-.49-1.77-.58-.24-1.6.91-1.6-1.6.91-1.6-.24-.58-1.77-.49V6.87l1.77-.49.24-.58-.91-1.6 1.6-1.6 1.6.91.58-.24.49-1.77h2.26l.49 1.77.58.24 1.6-.91 1.6 1.6-.91 1.6z"/><circle cx="8" cy="8" r="2"/>"#;
    History => "history", r#"<path d="M5.5 4h8M5.5 8h8M5.5 12h8M2.5 4h.01M2.5 8h.01M2.5 12h.01"/>"#;
    Search => "search", r#"<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5 14 14"/>"#;
    Terminal => "terminal", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M4.5 6l2 2-2 2M8 10.5h3.5"/>"#;
    Database => "database", r#"<ellipse cx="8" cy="4" rx="5" ry="2"/><path d="M3 4v8c0 1.1 2.24 2 5 2s5-.9 5-2V4M3 8c0 1.1 2.24 2 5 2s5-.9 5-2"/>"#;
    Grid => "grid", r#"<rect x="2" y="2" width="5" height="5" rx="1"/><rect x="9" y="2" width="5" height="5" rx="1"/><rect x="2" y="9" width="5" height="5" rx="1"/><rect x="9" y="9" width="5" height="5" rx="1"/>"#;
    Columns => "columns", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M6 2.5v11M10 2.5v11"/>"#;
    Mirror => "mirror", r#"<path d="M8 1.5v13" stroke-dasharray="1.5 1.5"/><path d="M6 4 2 12h4z"/><path d="M10 4l4 8h-4z"/>"#;
    FlipV => "flip-v", r#"<path d="M1.5 8h13" stroke-dasharray="1.5 1.5"/><path d="M4 6 12 2v4z"/><path d="M4 10l8 4v-4z"/>"#;
    TurnLeft => "turn-left", r#"<path d="M3.5 8a4.5 4.5 0 1 0 1.3-3.2"/><path d="M4.5 2v3h3"/>"#;
    TurnRight => "turn-right", r#"<path d="M12.5 8a4.5 4.5 0 1 1-1.3-3.2"/><path d="M11.5 2v3h-3"/>"#;
    Night => "night", r#"<path d="M13.5 9.5A5.75 5.75 0 1 1 6.5 2.5a4.5 4.5 0 0 0 7 7z"/>"#;
    Check => "check", r#"<path d="M3 8.5l3 3 7-7"/>"#;
    Play => "play", r#"<path d="M5 3.5v9l7.5-4.5z"/>"#;
    Pause => "pause", r#"<path d="M5.5 3.5v9M10.5 3.5v9"/>"#;
    Quieter => "quieter", r#"<path d="M2 6.5h2.5L8 3.5v9L4.5 9.5H2z"/><path d="M10.5 6.5a2.2 2.2 0 0 1 0 3"/>"#;
    Muted => "muted", r#"<path d="M2 6.5h2.5L8 3.5v9L4.5 9.5H2z"/><path d="M10.5 6.5l3 3M13.5 6.5l-3 3"/>"#;
    Louder => "louder", r#"<path d="M2 6.5h2.5L8 3.5v9L4.5 9.5H2z"/><path d="M10.5 6.5a2.2 2.2 0 0 1 0 3M12.5 4.5a5.5 5.5 0 0 1 0 7"/>"#;
    Blank => "blank", "";
    Code => "code", r#"<path d="M5 4.5 1.5 8 5 11.5M11 4.5 14.5 8 11 11.5M9.25 3l-2.5 10"/>"#;
    List => "list", r#"<path d="M5.5 4h8M5.5 8h8M5.5 12h8M2.5 4h.01M2.5 8h.01M2.5 12h.01"/>"#;
    Sidebar => "sidebar", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M6 2.5v11M3.5 5h1M3.5 7h1"/>"#;
    Backups => "backups", r#"<path d="M2.5 8a5.5 5.5 0 1 0 1.6-3.9"/><path d="M2.5 2.5v3h3M8 5v3l2 1.5"/>"#;
    Filter => "filter", r#"<path d="M2.5 3h11L9.2 8.3v4.4l-2.4 1.2V8.3z"/>"#;
    FolderSwap => "folder-swap", r#"<path d="M1.5 12.5v-9a1 1 0 0 1 1-1h3.5l1.5 2h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z"/><path d="M10.5 8.5a2.5 2.5 0 1 1-.9-1.9"/><path d="M10 5.5v1.5h-1.5"/>"#;
    Book => "book", r#"<path d="M8 4.5C6.5 3.5 4.5 3 2 3v9.5c2.5 0 4.5.5 6 1.5 1.5-1 3.5-1.5 6-1.5V3c-2.5 0-4.5.5-6 1.5zM8 4.5V14"/>"#;
    ToPrevPart => "to-prev-part", r#"<path d="M2.5 2.5h11M8 12.5v-7M5.5 8 8 5.5 10.5 8M3 10.5h2M11 10.5h2M3 13.5h3M10 13.5h3"/>"#;
    Menu => "menu", r#"<path d="M2.5 4h11M2.5 8h11M2.5 12h11"/>"#;
    ToNextPart => "to-next-part", r#"<path d="M2.5 13.5h11M8 3.5v7M5.5 8 8 10.5 10.5 8M3 5.5h2M11 5.5h2M3 2.5h3M10 2.5h3"/>"#;
    RestoreHere => "restore-here", r#"<path d="M1.5 12.5v-9a1 1 0 0 1 1-1h3.5l1.5 2h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z"/><path d="M8 6.5v4.5M6 9l2 2 2-2"/>"#;
    Text => "text", r#"<path d="M3 3.5h10M8 3.5v9.5"/>"#;
    Wifi => "wifi", r#"<path d="M1.5 6a9.5 9.5 0 0 1 13 0M3.8 8.6a6.2 6.2 0 0 1 8.4 0M6.1 11.1a2.9 2.9 0 0 1 3.8 0M8 13.5h.01"/>"#;
    Replace => "replace", r#"<rect x="1.5" y="1.5" width="5" height="4" rx="1"/><path d="M6.5 3.5H9a1.5 1.5 0 0 1 1.5 1.5v3M8.5 6.5l2 2 2-2"/><rect x="7.5" y="10" width="6" height="4.5" rx="1"/>"#;
    ReplaceAll => "replace-all", r#"<rect x="1.5" y="1.5" width="5" height="4" rx="1"/><path d="M6.5 3.5H9a1.5 1.5 0 0 1 1.5 1.5v2.5M8.5 5.5l2 2 2-2"/><rect x="6.5" y="10.5" width="6" height="4" rx="1"/><path d="M8.5 10.5V9.5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1h-1"/>"#;
    SoundOn => "sound-on", r#"<path d="M2.5 6v4h2.5l3.5 3V3L5 6z"/><path d="M10.5 6a2.5 2.5 0 0 1 0 4M12 4.5a5 5 0 0 1 0 7"/>"#;
    SoundOff => "sound-off", r#"<path d="M2.5 6v4h2.5l3.5 3V3L5 6z"/><path d="M10.5 6.5l3 3M13.5 6.5l-3 3"/>"#;
    Highlight => "highlight", r#"<path d="M5.5 10.5l-1 3h3l1-1M5.5 10.5l6-6 2 2-6 6zM2.5 14.5h4"/>"#;
    Lock => "lock", r#"<rect x="3" y="7" width="10" height="7" rx="1.5"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2M8 10v1.5"/>"#;
    Diagram => "diagram", r#"<rect x="1.5" y="2" width="5.5" height="4.5" rx="1"/><rect x="9" y="9.5" width="5.5" height="4.5" rx="1"/><path d="M7 4.25h2.5a1.5 1.5 0 0 1 1.5 1.5V9.5"/>"#;
    Table => "table", r#"<rect x="2" y="2.5" width="12" height="11" rx="1.5"/><path d="M2 6h12M2 9.75h12M6.5 6v7.5"/>"#;
    PlayAll => "play-all", r#"<path d="M2.5 3.5v9l5-4.5zM8.5 3.5v9l5-4.5z"/>"#;
    Pin => "pin", r#"<path d="M6 2.5h4M7 2.5v4L4.5 9.5h7L9 6.5v-4M8 9.5v4"/>"#;
    Unlock => "unlock", r#"<rect x="3" y="7" width="10" height="7" rx="1.5"/><path d="M5.5 7V5a2.5 2.5 0 0 1 4.9-.7M8 10v1.5"/>"#;
    Null => "null", r#"<circle cx="8" cy="8" r="4.5"/><path d="M3.5 12.5l9-9"/>"#;
    Export => "export", r#"<path d="M8 10V2.5M5 5.5l3-3 3 3M2.5 10.5v3h11v-3"/>"#;
    Indent => "indent", r#"<path d="M7 3.5h7M7 8h7M7 12.5h7M2 5.5 4.5 8 2 10.5"/>"#;
    Outdent => "outdent", r#"<path d="M7 3.5h7M7 8h7M7 12.5h7M4.5 5.5 2 8l2.5 2.5"/>"#;
    RowPlus => "row-plus", r#"<rect x="1.5" y="3.5" width="9" height="4" rx="1"/><path d="M1.5 11.5h6M12.5 9v5M10 11.5h5"/>"#;
    Unplug => "unplug", r#"<path d="M5.5 1.5v3.5M10.5 1.5v3.5M3.5 5h9v2a4.5 4.5 0 0 1-9 0zM8 11.5v3M1.5 1.5l13 13"/>"#;
    Format => "format", r#"<path d="M2 3h12M5 6.5h9M5 10h9M2 13.5h8"/>"#;
    // Arrows closing in on a line, from above and below.
    Minify => "minify", r#"<path d="M2.5 8h11M8 1.5v4M6 3.75 8 5.5l2-1.75M8 14.5v-4M6 12.25l2-1.75 2 1.75"/>"#;
    Sort => "sort", r#"<path d="M2.5 4h7M2.5 8h5M2.5 12h3M12 3v10M9.5 10.5 12 13l2.5-2.5"/>"#;
    Keyboard => "keyboard", r#"<rect x="1.5" y="4" width="13" height="8.5" rx="1.5"/><path d="M4 6.75h.5M6.5 6.75h.5M9 6.75h.5M11.5 6.75h.5M5 9.75h6"/>"#;
    Group => "group", r#"<path d="M2.5 3h11M5 5.5h8.5M5 8h8.5M2.5 10.5h11M5 13h8.5"/>"#;
    Crop => "crop", r#"<path d="M4.5 1.5v10h10M1.5 4.5h10v10"/>"#;
    Desktop => "desktop", r#"<rect x="1.5" y="2.5" width="13" height="8.5" rx="1.5"/><path d="M8 11v2.5M5 13.5h6"/>"#;
    NewTab => "new-tab", r#"<path d="M7 3.5H3.5a1 1 0 0 0-1 1v8a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V9"/><path d="M9.5 2.5h4v4M13.5 2.5 7.5 8.5"/>"#;
    Compare => "compare", r#"<rect x="1.5" y="3" width="5.5" height="10" rx="1"/><rect x="9" y="3" width="5.5" height="10" rx="1"/>"#;
    // An eraser, for taking away what's typed, chosen or found: not Close, which shuts a thing.
    Clear => "clear", r#"<path d="M6.5 13.5 2.6 9.6a1.2 1.2 0 0 1 0-1.7l5.3-5.3a1.2 1.2 0 0 1 1.7 0l3.8 3.8a1.2 1.2 0 0 1 0 1.7L7.5 13.5zM5 6.6l4.4 4.4M7.5 13.5h6"/>"#;
    // A window with its preview panel on the right: not Eye, which is Open as.
    Preview => "preview", r#"<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M8.5 2.5v11"/><rect x="10.5" y="5.5" width="2" height="2" rx=".5"/><path d="M10.5 10h2"/>"#;
    Sum => "sum", r#"<path d="M12 3.5H4.5L8.5 8l-4 4.5H12"/>"#;
    ExpandAll => "expand-all", r#"<path d="M5 5.5 8 2.5 11 5.5"/><path d="M5 10.5 8 13.5 11 10.5"/>"#;
    CollapseAll => "collapse-all", r#"<path d="M5 2.5 8 5.5 11 2.5"/><path d="M5 13.5 8 10.5 11 13.5"/>"#;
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
