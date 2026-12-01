//! Colours for light and dark mode, following the system's setting: the web view's tokens
//! (`styles/base.css`), so both UIs look alike.

use gpui::{rgb, App, Global, Rgba, WindowAppearance};

#[derive(Clone, Copy)]
pub struct Theme {
    /// The list's background (`--panel`).
    pub bg: Rgba,
    /// The sidebar, bars and menus (`--bg`).
    pub side: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub line: Rgba,
    pub stripe: Rgba,
    pub hover: Rgba,
    pub selected: Rgba,
    pub accent: Rgba,
    /// Text on `accent`.
    pub on_accent: Rgba,
    pub danger: Rgba,
    pub ok: Rgba,
    /// Code: comment, string, number, keyword, type, function, tag, attribute.
    pub tok: [Rgba; 8],
}

impl Theme {
    pub fn for_appearance(a: WindowAppearance) -> Theme {
        match a {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Theme {
                bg: rgb(0x1c1f26),
                side: rgb(0x14161b),
                text: rgb(0xe8eaf0),
                muted: rgb(0x9aa3b2),
                line: rgb(0x2c313b),
                stripe: rgb(0x1f222a),
                hover: rgb(0x252a33),
                selected: rgb(0x263352),
                accent: rgb(0x5b8cff),
                on_accent: rgb(0x0d1117),
                danger: rgb(0xff6b5e),
                ok: rgb(0x4cc38a),
                tok: [
                    rgb(0x8b949e),
                    rgb(0xa5d6ff),
                    rgb(0x79c0ff),
                    rgb(0xff7b72),
                    rgb(0xffa657),
                    rgb(0xd2a8ff),
                    rgb(0x7ee787),
                    rgb(0x79c0ff),
                ],
            },
            WindowAppearance::Light | WindowAppearance::VibrantLight => Theme {
                bg: rgb(0xffffff),
                side: rgb(0xf6f7f9),
                text: rgb(0x1b1f27),
                muted: rgb(0x667085),
                line: rgb(0xe3e6eb),
                stripe: rgb(0xfafbfc),
                hover: rgb(0xeef2f8),
                selected: rgb(0xe2eafc),
                accent: rgb(0x2f6fed),
                on_accent: rgb(0xffffff),
                danger: rgb(0xc4372b),
                ok: rgb(0x1f8a4c),
                tok: [
                    rgb(0x6e7781),
                    rgb(0x0a3069),
                    rgb(0x0550ae),
                    rgb(0xcf222e),
                    rgb(0x953800),
                    rgb(0x8250df),
                    rgb(0x116329),
                    rgb(0x0550ae),
                ],
            },
        }
    }
}

/// The window's colours, for every view: set by `app::Ferry` when the system's appearance
/// changes.
impl Global for Theme {}

pub fn theme(cx: &App) -> Theme {
    *cx.global::<Theme>()
}

/// A monospaced font that's there on each system, for code.
pub const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(windows) {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};
