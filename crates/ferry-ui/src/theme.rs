//! The look of the window: colours by role for light and dark mode (following the system's
//! setting), and the sizes, corners and shadows every view shares.
//!
//! The window is a darker frame (the sidebar and the bars around the panes) with the panes on a
//! raised sheet of paper. Only a few colours are picked by hand: the frame, the paper, the
//! overlay (menus, tooltips, dialogs), the ink and the accent. The rest are ink or accent laid
//! over them at a set strength, so text, lines and hover washes look right on any surface. A
//! state (hovered, pressed, off) is always its own colour, never the element made see-through.
//!
//! The colours follow Arke's (github.com/Koimsurai/Arke): neutral greys and a near-black frame.
//! Only the values were taken, sampled from its screenshots; no code.
//!
//! The accent is chosen in Settings > General (`Accent`, Blue by default). Each colour has a
//! shade per mode, Tailwind-like: in dark mode a light one (400, with 300 under the pointer and
//! 500 pressed) with dark text on it; in light mode a deep one (600 to 700, then 800 to 900,
//! so white text on it reads at 4.5:1 or more). Orange keeps the values sampled from Arke.
//! The neutral greys don't change with it.

use gpui::{point, px, rgb, App, BoxShadow, Global, Hsla, Pixels, Rgba, WindowAppearance};
use serde::{Deserialize, Serialize};

/// The colour of buttons, selections and the active pane's edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    #[default]
    Blue,
    Orange,
    Green,
    Purple,
    Red,
    Teal,
    Pink,
}

impl Accent {
    pub const ALL: [Accent; 7] = [
        Accent::Blue,
        Accent::Orange,
        Accent::Green,
        Accent::Purple,
        Accent::Red,
        Accent::Teal,
        Accent::Pink,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Accent::Blue => "Blue",
            Accent::Orange => "Orange",
            Accent::Green => "Green",
            Accent::Purple => "Purple",
            Accent::Red => "Red",
            Accent::Teal => "Teal",
            Accent::Pink => "Pink",
        }
    }

    /// The accent, under the pointer and pressed, as hex: for the dark palette and the light.
    fn shades(self, dark: bool) -> [u32; 3] {
        match (self, dark) {
            (Accent::Blue, true) => [0x60a5fa, 0x93c5fd, 0x3b82f6],
            (Accent::Blue, false) => [0x2563eb, 0x1d4ed8, 0x1e40af],
            (Accent::Orange, true) => [0xfb923c, 0xfdab6b, 0xf97316],
            (Accent::Orange, false) => [0xc2410c, 0xa8380a, 0x9a3412],
            (Accent::Green, true) => [0x4ade80, 0x86efac, 0x22c55e],
            (Accent::Green, false) => [0x15803d, 0x166534, 0x14532d],
            (Accent::Purple, true) => [0xc084fc, 0xd8b4fe, 0xa855f7],
            (Accent::Purple, false) => [0x9333ea, 0x7e22ce, 0x6b21a8],
            (Accent::Red, true) => [0xf87171, 0xfca5a5, 0xef4444],
            (Accent::Red, false) => [0xdc2626, 0xb91c1c, 0x991b1b],
            (Accent::Teal, true) => [0x2dd4bf, 0x5eead4, 0x14b8a6],
            (Accent::Teal, false) => [0x0f766e, 0x115e59, 0x134e4a],
            (Accent::Pink, true) => [0xf472b6, 0xf9a8d4, 0xec4899],
            (Accent::Pink, false) => [0xdb2777, 0xbe185d, 0x9d174d],
        }
    }

    /// The app icon's colours in this accent, as hex: its gradient's top and bottom, the folder's
    /// back and the arrow (Tailwind's 400, 600, 100 and 700; Orange is the drawn icon's own).
    pub fn icon_colours(self) -> [u32; 4] {
        match self {
            Accent::Blue => [0x60a5fa, 0x2563eb, 0xdbeafe, 0x1d4ed8],
            Accent::Orange => [0xfb923c, 0xea580c, 0xffe7d4, 0xc2410c],
            Accent::Green => [0x4ade80, 0x16a34a, 0xdcfce7, 0x15803d],
            Accent::Purple => [0xc084fc, 0x9333ea, 0xf3e8ff, 0x7e22ce],
            Accent::Red => [0xf87171, 0xdc2626, 0xfee2e2, 0xb91c1c],
            Accent::Teal => [0x2dd4bf, 0x0d9488, 0xccfbf1, 0x0f766e],
            Accent::Pink => [0xf472b6, 0xdb2777, 0xfce7f3, 0xbe185d],
        }
    }

    /// The colour of Settings' swatch: the accent as the palette of `dark` has it.
    pub fn swatch(self, dark: bool) -> Rgba {
        rgb(self.shades(dark)[0])
    }

    /// Text on the accent: near black on the dark palette's light shades, white on the light's.
    fn on(self, dark: bool) -> u32 {
        match (self, dark) {
            (Accent::Orange, true) => 0x1c0d03,
            (_, true) => 0x0b0f14,
            (_, false) => 0xffffff,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Theme {
    /// The paper the panes sit on: lists, previews, editors.
    pub bg: Rgba,
    /// The frame around the paper: the sidebar and the window's bars.
    pub side: Rgba,
    /// Menus, tooltips, dialogs and other surfaces that float over the window.
    pub overlay: Rgba,
    /// The main text.
    pub text: Rgba,
    /// Secondary text: details, labels, inactive icons.
    pub muted: Rgba,
    /// Captions, column headings, key hints.
    pub subtle: Rgba,
    /// Text and icons of something that can't be used now.
    pub disabled: Rgba,
    /// Hairlines between parts.
    pub line: Rgba,
    /// The edge of a control: buttons, fields, check boxes.
    pub line_strong: Rgba,
    /// The wash under a row or button the pointer is on.
    pub hover: Rgba,
    /// A stronger wash: an icon button under the pointer, a pressed row.
    pub hover_strong: Rgba,
    /// A selected row: the accent, lightly.
    pub selected: Rgba,
    /// A selected row in a pane that isn't the active one.
    pub selected_idle: Rgba,
    /// Selected text: the accent, strongly enough to see which letters are in it.
    pub text_sel: Rgba,
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub accent_pressed: Rgba,
    /// Text on `accent`.
    pub on_accent: Rgba,
    pub danger: Rgba,
    pub ok: Rgba,
    pub warn: Rgba,
    /// Behind a dialog: the window, dimmed.
    pub veil: Rgba,
    /// Behind the command palette: lighter than `veil`.
    pub scrim: Rgba,
    /// Whether this is the dark palette, for shadows.
    pub dark: bool,
    /// Code: comment, string, number, keyword, type, function, tag, attribute.
    pub tok: [Rgba; 8],
}

/// `c` at strength `a` (0 to 1), to lay over a surface.
fn at(c: u32, a: f32) -> Rgba {
    let mut r = rgb(c);
    r.a = a;
    r
}

impl Theme {
    pub fn new(a: WindowAppearance, pick: Accent) -> Theme {
        match a {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => {
                let ink = 0xe6e6e8;
                let [accent, hover, pressed] = pick.shades(true);
                Theme {
                    bg: rgb(0x18191b),
                    side: rgb(0x0f0f11),
                    overlay: rgb(0x222325),
                    text: rgb(ink),
                    muted: at(ink, 0.72),
                    subtle: at(ink, 0.52),
                    disabled: at(ink, 0.30),
                    line: at(ink, 0.09),
                    line_strong: at(ink, 0.18),
                    hover: at(ink, 0.05),
                    hover_strong: at(ink, 0.09),
                    selected: at(accent, 0.12),
                    selected_idle: at(ink, 0.08),
                    text_sel: at(accent, 0.42),
                    accent: rgb(accent),
                    accent_hover: rgb(hover),
                    accent_pressed: rgb(pressed),
                    on_accent: rgb(pick.on(true)),
                    danger: rgb(0xff6b5e),
                    ok: rgb(0x4cc38a),
                    warn: rgb(0xe0a040),
                    veil: at(0x000000, 0.55),
                    scrim: at(0x000000, 0.30),
                    dark: true,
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
                }
            }
            WindowAppearance::Light | WindowAppearance::VibrantLight => {
                let ink = 0x1b1b1f;
                let [accent, hover, pressed] = pick.shades(false);
                Theme {
                    bg: rgb(0xffffff),
                    side: rgb(0xf3f3f3),
                    overlay: rgb(0xffffff),
                    text: rgb(ink),
                    muted: at(ink, 0.72),
                    subtle: at(ink, 0.54),
                    disabled: at(ink, 0.32),
                    line: at(ink, 0.09),
                    line_strong: at(ink, 0.18),
                    hover: at(ink, 0.045),
                    hover_strong: at(ink, 0.08),
                    selected: at(accent, 0.12),
                    selected_idle: at(ink, 0.07),
                    text_sel: at(accent, 0.32),
                    accent: rgb(accent),
                    accent_hover: rgb(hover),
                    accent_pressed: rgb(pressed),
                    on_accent: rgb(pick.on(false)),
                    danger: rgb(0xc4372b),
                    ok: rgb(0x1f8a4c),
                    warn: rgb(0xb36b00),
                    veil: at(0x000000, 0.32),
                    scrim: at(0x000000, 0.16),
                    dark: false,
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
                }
            }
        }
    }

    fn shade(&self, a_dark: f32, a_light: f32, y: f32, blur: f32) -> BoxShadow {
        let mut c: Hsla = gpui::black();
        c.a = if self.dark { a_dark } else { a_light };
        BoxShadow {
            color: c,
            offset: point(px(0.), px(y)),
            blur_radius: px(blur),
            spread_radius: px(0.),
            inset: false,
        }
    }

    /// The paper sheet's lift off the frame.
    pub fn raised(&self) -> Vec<BoxShadow> {
        vec![
            self.shade(0.35, 0.06, 1., 3.),
            self.shade(0.20, 0.04, 2., 8.),
        ]
    }

    /// A menu or tooltip.
    pub fn floating(&self) -> Vec<BoxShadow> {
        vec![
            self.shade(0.40, 0.10, 2., 6.),
            self.shade(0.30, 0.10, 8., 24.),
        ]
    }

    /// A dialog, the furthest up.
    pub fn dialog(&self) -> Vec<BoxShadow> {
        vec![
            self.shade(0.45, 0.12, 4., 12.),
            self.shade(0.40, 0.16, 16., 48.),
        ]
    }
}

/// The window's colours, for every view: set by `app::Ferry` when the system's appearance
/// changes.
impl Global for Theme {}

pub fn theme(cx: &App) -> Theme {
    *cx.global::<Theme>()
}

/// Sizes, in multiples of 4 where they can be.
pub mod size {
    use super::*;

    /// Settings > General's Compact: lower rows and less room around things. Read while
    /// drawing, so the whole window follows it once it's redrawn.
    static COMPACT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub fn set_compact(on: bool) {
        COMPACT.store(on, std::sync::atomic::Ordering::Relaxed)
    }

    pub fn compact() -> bool {
        COMPACT.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The sizes Settings > General offers for the app's words: least, usual, most. The
    /// usual is the size of most of them (`text_xs`), the window's rem being 4/3 of it.
    pub const UI_TEXT: (f32, f32, f32) = (10., 12., 16.);
    /// And for the code editor's.
    pub const CODE_TEXT: (f32, f32, f32) = (9., 13., 24.);

    /// The code editor's size, kept as `f32` bits.
    static CODE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// Settings > General's size for code; read while drawing, as Compact is.
    pub fn set_code_text(pt: f32) {
        let pt = pt.clamp(CODE_TEXT.0, CODE_TEXT.2);
        CODE.store(pt.to_bits(), std::sync::atomic::Ordering::Relaxed)
    }

    /// The code editor's text size.
    pub fn code_text() -> f32 {
        match CODE.load(std::sync::atomic::Ordering::Relaxed) {
            0 => CODE_TEXT.1,
            bits => f32::from_bits(bits),
        }
    }

    /// The height of a line of code: 20 at the usual 13, in step with the size.
    pub fn code_line() -> f32 {
        (code_text() * 20. / 13.).round()
    }

    /// The window's rem for the app's words at `pt` (Settings > General).
    pub fn rem(pt: f32) -> Pixels {
        px(pt.clamp(UI_TEXT.0, UI_TEXT.2) * 4. / 3.)
    }

    /// A list row, a sidebar item, a standard control.
    pub fn row() -> f32 {
        if compact() {
            26.
        } else {
            32.
        }
    }
    /// A menu row, a segmented control.
    pub const CTL_MD: f32 = 30.;
    /// An icon button, a small control.
    pub const CTL_SM: f32 = 26.;
    /// A compact word button.
    pub const CTL_XS: f32 = 24.;
    /// The activity bar's width, down the window's left edge.
    pub const ACTIVITY: f32 = 36.;
    /// The sidebar's width, until it's dragged.
    pub const SIDEBAR: f32 = 200.;
    /// The preview's width beside the files, until it's dragged.
    pub const PREVIEW: f32 = 340.;
    /// The gap between the frame's edge and the paper.
    pub fn inset() -> f32 {
        if compact() {
            2.
        } else {
            4.
        }
    }

    fn corner(r: f32) -> Pixels {
        px(r)
    }
    /// Corners: small marks and tags.
    pub fn r2() -> Pixels {
        corner(2.)
    }

    /// Corners: controls up to 24 px tall.
    pub fn r4() -> Pixels {
        corner(4.)
    }
    /// Corners: controls of 26 to 32 px, rows, menu rows, cards.
    pub fn r8() -> Pixels {
        corner(8.)
    }
    /// Corners: buttons and boxes drawn by hand (GPUI's `rounded_md`).
    pub fn r6() -> Pixels {
        corner(6.)
    }
    /// Corners: the paper, menus, dialogs.
    pub fn r12() -> Pixels {
        corner(12.)
    }
}

/// The code editor's font: the one picked in Settings > General, else [`MONO`].
pub fn code_font(cx: &gpui::App) -> gpui::SharedString {
    let f = &crate::settings::prefs_ref(cx).code_font;
    if f.is_empty() {
        MONO.into()
    } else {
        f.clone().into()
    }
}

/// A monospaced font that's there on each system, for code.
pub const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(windows) {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(c: Rgba) -> f32 {
        let f = |v: f32| {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }

    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn every_accent_reads_in_both_modes() {
        for pick in Accent::ALL {
            for a in [WindowAppearance::Light, WindowAppearance::Dark] {
                let t = Theme::new(a, pick);
                for (name, c) in [
                    ("accent", t.accent),
                    ("hover", t.accent_hover),
                    ("pressed", t.accent_pressed),
                ] {
                    let r = contrast(t.on_accent, c);
                    assert!(r >= 4.5, "{} {name} {a:?}: {r:.2}", pick.name());
                }
                assert_eq!(t.selected.r, t.accent.r);
            }
        }
    }

    #[test]
    fn blue_is_the_default_and_orange_keeps_arkes_values() {
        assert_eq!(Accent::default(), Accent::Blue);
        let t = Theme::new(WindowAppearance::Dark, Accent::Orange);
        assert_eq!(t.accent, rgb(0xfb923c));
        assert_eq!(t.on_accent, rgb(0x1c0d03));
        let t = Theme::new(WindowAppearance::Light, Accent::Orange);
        assert_eq!(t.accent_hover, rgb(0xa8380a));
    }
}
