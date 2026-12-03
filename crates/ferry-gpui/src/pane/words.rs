//! Fixed words and lists: names that differ by system, and the kinds of file the pane opens.

/// Kinds of file that open in the editor, as in the Tauri app (`src/app/util.rs`), with code.
pub(super) const TEXT_EXTS: &[&str] = &[
    "txt",
    "md",
    "markdown",
    "json",
    "xml",
    "html",
    "htm",
    "xhtml",
    "css",
    "js",
    "ts",
    "csv",
    "tsv",
    "log",
    "ini",
    "conf",
    "cfg",
    "yaml",
    "yml",
    "toml",
    "properties",
    "opf",
    "ncx",
    "svg",
    "srt",
    "vtt",
    "sh",
    "rs",
    "py",
    "c",
    "h",
    "cpp",
    "hpp",
    "java",
    "kt",
    "go",
    "rb",
    "php",
    "lua",
    "sql",
    "swift",
    "cs",
    "jsx",
    "tsx",
    "vue",
    "scss",
    "less",
    "bat",
    "ps1",
    "gradle",
];
/// Files bigger than this get no thumbnail (unless the system makes it), as in the Tauri app.
/// Thumbnails a pane keeps before it starts over.
pub(super) const THUMBS_KEPT: usize = 2000;
pub(super) const THUMB_EXTS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp", "epub"];

/// Keys as each system writes them: the Mac's signs there, words elsewhere.
pub const fn keys(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// Download's words: where the file goes.
pub(super) const DOWNLOAD: &str = if cfg!(target_os = "macos") {
    "Download to the Mac…"
} else if cfg!(windows) {
    "Download to the PC…"
} else {
    "Download to the computer…"
};

pub fn trash_name() -> &'static str {
    if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    }
}

/// What Quick Look is called: elsewhere than the Mac the file opens in its default app.
pub const QUICK_LOOK: &str = if cfg!(target_os = "macos") {
    "Quick Look"
} else {
    "Open in default app"
};

/// The system's window about a file: Finder's, Explorer's, the file manager's.
pub const PROPERTIES: &str = if cfg!(target_os = "macos") {
    "Get Info"
} else {
    "Properties"
};
