//! Colours for light and dark mode, following the system's setting as the web view's
//! `styles/base.css` does.

use gpui::{rgb, Rgba, WindowAppearance};

#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Rgba,
    pub side: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub line: Rgba,
    pub stripe: Rgba,
    pub hover: Rgba,
    pub selected: Rgba,
    pub accent: Rgba,
    pub danger: Rgba,
}

impl Theme {
    pub fn for_appearance(a: WindowAppearance) -> Theme {
        match a {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Theme {
                bg: rgb(0x1e1f22),
                side: rgb(0x26272b),
                text: rgb(0xe6e6e8),
                muted: rgb(0x9a9ca3),
                line: rgb(0x34353a),
                stripe: rgb(0x232427),
                hover: rgb(0x2e3036),
                selected: rgb(0x2b4a7a),
                accent: rgb(0x6aa5ff),
                danger: rgb(0xff7a70),
            },
            WindowAppearance::Light | WindowAppearance::VibrantLight => Theme {
                bg: rgb(0xffffff),
                side: rgb(0xf3f3f5),
                text: rgb(0x1d1d1f),
                muted: rgb(0x6e6e73),
                line: rgb(0xe2e2e6),
                stripe: rgb(0xf7f7f9),
                hover: rgb(0xeceef3),
                selected: rgb(0xcfe0ff),
                accent: rgb(0x2f6fdf),
                danger: rgb(0xc8352b),
            },
        }
    }
}
