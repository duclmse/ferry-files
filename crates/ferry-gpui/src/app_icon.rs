//! The app's icon, a folder with a two-headed arrow (`assets/icon.svg`), drawn in the accent
//! colour. GPUI has no call for it, so each system gets it its own way:
//! - macOS: set on the Dock at launch and when the accent changes, as the app runs without a
//!   bundle to carry it, redrawn from the SVG in the accent's colours.
//! - Windows: built into the exe as icon resource 1 (`build.rs`), which GPUI's windows load.
//! - Linux: the desktop file `assets/ferry-gpui.desktop` names it, found by the windows'
//!   app id (`APP_ID`).
//!
//! Windows' and Linux's icons are files made before the app runs, so they keep the drawn
//! (orange) colours.

use crate::theme::Accent;

/// The windows' app id, the name the desktop file and its icon go by on Linux.
pub const APP_ID: &str = "ferry-gpui";

/// The icon as drawn, in orange.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const SVG: &str = include_str!("../assets/icon.svg");

/// The icon's SVG with its orange swapped for `accent`'s colours.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn tinted(accent: Accent) -> String {
    let drawn = Accent::Orange.icon_colours();
    let mut svg = SVG.to_string();
    for (from, to) in drawn.iter().zip(accent.icon_colours()) {
        svg = svg.replace(&format!("#{from:06x}"), &format!("#{to:06x}"));
    }
    svg
}

/// The icon in `accent`, `px` square, as a PNG.
#[cfg(target_os = "macos")]
fn png(accent: Accent, px: u32) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(&tinted(accent), &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(px, px)?;
    let scale = px as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let rgba: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    let img = image::RgbaImage::from_raw(px, px, rgba)?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Puts the icon, in `accent`, on the Dock. Call on the main thread once the app is running.
#[cfg(target_os = "macos")]
pub fn show(accent: Accent) {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    const DRAWN: &[u8] = include_bytes!("../assets/icon.png");
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let made = png(accent, 512);
    let data = NSData::with_bytes(made.as_deref().unwrap_or(DRAWN));
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    // SAFETY: on the main thread (the marker), with an image AppKit keeps its own reference to.
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
}

/// Elsewhere the icon comes with the exe or the desktop file.
#[cfg(not(target_os = "macos"))]
pub fn show(_: Accent) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_accent_recolours_all_of_the_orange() {
        let drawn = Accent::Orange.icon_colours();
        for a in Accent::ALL.into_iter().filter(|a| *a != Accent::Orange) {
            let svg = tinted(a);
            for c in drawn {
                assert!(!svg.contains(&format!("#{c:06x}")), "{a:?} keeps #{c:06x}");
            }
        }
        assert_eq!(tinted(Accent::Orange), SVG);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_icon_draws_as_a_png() {
        let png = png(Accent::Blue, 64).expect("drawn");
        assert!(png.starts_with(b"\x89PNG"));
    }
}
