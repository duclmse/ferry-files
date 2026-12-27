//! Fixed words and lists: names that differ by system, and the kinds of file the pane opens.

/// Kinds of file that don't open in the editor, known without looking inside: not text, or text
/// that's only of use in its app (a link to a web page, RTF). Pictures, videos, archives and
/// such are known by their own lists (`Pane::opens_as_text`).
pub(super) const OTHER_EXTS: &[&str] = &[
    "doc", "docx", "docm", "xls", "xlsx", "xlsm", "xlsb", "ppt", "pptx", "odt", "ods", "odp",
    "pages", "numbers", "rtf", "ps", "eps", "ai", "psd", "indd", "sketch", "webloc", "url", "lnk",
    "ttf", "otf", "ttc", "woff", "woff2", "exe", "dll", "msi", "dmg", "pkg", "deb", "rpm",
    "appimage", "so", "dylib", "a", "o", "lib", "rlib", "class", "pyc", "wasm", "mobi", "azw3",
];

/// Kinds of file that open in the editor, with code.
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
/// Thumbnails a pane keeps before it starts over.
pub(super) const THUMBS_KEPT: usize = 300;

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

/// Has the computer shown download a file itself (`app/web_downloads.rs`).
pub const FROM_WEB: &str = "Download from a web address…";
/// Picks a computer to send what's picked to (`app/nearby.rs`).
pub const SEND_NEARBY: &str = "Send to a nearby computer…";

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
