//! The app's icon, a folder with a two-headed arrow (`assets/icon.svg`), drawn in the accent
//! colour. GPUI has no call for it, so each system gets it its own way:
//! - macOS: set on the Dock at launch and when the accent changes, as the app runs without a
//!   bundle to carry it.
//! - Windows: the exe carries the drawn (orange) one as icon resource 1 (`build.rs`), which
//!   GPUI's windows start with. `show` gives the windows, and their class for windows opened
//!   later, the icon in the accent: the title bar, the taskbar and Alt+Tab show it. Explorer,
//!   the Start menu and pinned shortcuts read the exe, so they keep the orange.
//! - Linux: the desktop file `assets/ferry-gpui.desktop` names the drawn icon, found by the
//!   windows' app id (`APP_ID`). Under X11, `show` also puts the icon in the accent on the
//!   windows (`_NET_WM_ICON`), which KDE's and most other taskbars show; GNOME's dock keeps the
//!   desktop file's. Under Wayland a window can't give its own icon to most desktops, so it
//!   stays the desktop file's.

use crate::theme::Accent;

/// The windows' app id, the name the desktop file and its icon go by on Linux.
pub const APP_ID: &str = "ferry-gpui";

/// The icon as drawn, in orange.
const SVG: &str = include_str!("../assets/icon.svg");

/// The icon's SVG with its orange swapped for `accent`'s colours.
fn tinted(accent: Accent) -> String {
    let drawn = Accent::Orange.icon_colours();
    let mut svg = SVG.to_string();
    for (from, to) in drawn.iter().zip(accent.icon_colours()) {
        svg = svg.replace(&format!("#{from:06x}"), &format!("#{to:06x}"));
    }
    svg
}

/// The icon in `accent`, `px` square, as RGBA pixels (not premultiplied), row by row.
fn rgba(accent: Accent, px: u32) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(&tinted(accent), &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(px, px)?;
    let scale = px as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

/// The icon in `accent`, `px` square, as a PNG.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn png(accent: Accent, px: u32) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(px, px, rgba(accent, px)?)?;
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

/// Gives the app's windows, and those opened later, the icon in `accent`. Call on the main
/// thread once a window is open.
#[cfg(target_os = "windows")]
pub fn show(accent: Accent) {
    win::show(accent);
}

/// Gives the app's windows the icon in `accent`, under X11. Call once a window is open, and
/// again after opening another.
#[cfg(target_os = "linux")]
pub fn show(accent: Accent) {
    if let Err(e) = x11::show(accent) {
        eprintln!("Couldn't give the windows the icon in the accent: {e}");
    }
}

/// Elsewhere the icon comes from the desktop file, if any.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn show(_: Accent) {}

#[cfg(target_os = "windows")]
mod win {
    use super::{png, Accent};
    use std::cell::Cell;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, DestroyIcon, EnumWindows, GetClassNameW,
        GetWindowThreadProcessId, SendMessageW, SetClassLongPtrW, GCLP_HICON, GCLP_HICONSM, HICON,
        ICON_BIG, ICON_SMALL, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON, WM_SETICON,
    };

    /// GPUI's window class (`platform/windows/window.rs`), which every window of the app has.
    const CLASS: &str = "Zed::Window";

    thread_local! {
        /// The icons last made, big and small: in use until the next ones replace them.
        static MADE: Cell<Option<(HICON, HICON)>> = const { Cell::new(None) };
    }

    /// The app's top-level GPUI windows.
    fn ours() -> Vec<HWND> {
        unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> windows::core::BOOL {
            let mut pid = 0u32;
            // SAFETY: `found` is the Vec `ours` passes, alive for the whole of EnumWindows.
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid == std::process::id() {
                    let mut name = [0u16; 64];
                    let n = GetClassNameW(hwnd, &mut name).max(0) as usize;
                    if String::from_utf16_lossy(&name[..n]) == CLASS {
                        (*(found.0 as *mut Vec<HWND>)).push(hwnd);
                    }
                }
            }
            true.into()
        }
        let mut found: Vec<HWND> = Vec::new();
        // SAFETY: the callback only pushes onto `found`, which outlives the call.
        let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut found as *mut Vec<HWND> as isize)) };
        found
    }

    /// The icon in `accent`, `px` square: from a PNG, which Windows takes as an icon's image.
    fn icon(accent: Accent, px: i32) -> Option<HICON> {
        let png = png(accent, px as u32)?;
        // SAFETY: plain data in; the icon is ours to destroy (no LR_SHARED).
        unsafe { CreateIconFromResourceEx(&png, true, 0x0003_0000, px, px, LR_DEFAULTCOLOR) }.ok()
    }

    pub fn show(accent: Accent) {
        let found = ours();
        let Some(&first) = found.first() else {
            return;
        };
        // Drawn at the sizes the first window's screen asks for, so Windows doesn't scale them.
        // SAFETY: plain queries of a window of ours.
        let (big_px, small_px) = unsafe {
            let dpi = GetDpiForWindow(first).max(96);
            (
                GetSystemMetricsForDpi(SM_CXICON, dpi).max(32),
                GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16),
            )
        };
        let (Some(big), Some(small)) = (icon(accent, big_px), icon(accent, small_px)) else {
            return;
        };
        // SAFETY: our own windows, on the thread that made them; the icons stay alive in MADE
        // until they're no longer anyone's.
        unsafe {
            // The class's icons, for the windows opened from now on (the player's).
            SetClassLongPtrW(first, GCLP_HICON, big.0 as isize);
            SetClassLongPtrW(first, GCLP_HICONSM, small.0 as isize);
            for hwnd in &found {
                for (size, icon) in [(ICON_BIG, big), (ICON_SMALL, small)] {
                    SendMessageW(
                        *hwnd,
                        WM_SETICON,
                        Some(WPARAM(size as usize)),
                        Some(LPARAM(icon.0 as isize)),
                    );
                }
            }
            // The exe's icon (GPUI's, loaded shared) is never destroyed: only those made here.
            if let Some((b, s)) = MADE.replace(Some((big, small))) {
                let _ = DestroyIcon(b);
                let _ = DestroyIcon(s);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod x11 {
    use super::{rgba, Accent};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode, Window};
    use x11rb::wrapper::ConnectionExt as _;

    /// The sizes put on the windows: taskbars, Alt+Tab and title bars pick the one they need.
    const SIZES: [u32; 4] = [16, 32, 64, 128];

    /// `_NET_WM_ICON`'s value: for each size its width, height and ARGB pixels.
    fn icon(accent: Accent) -> Vec<u32> {
        let mut data = Vec::new();
        for px in SIZES {
            let Some(rgba) = rgba(accent, px) else {
                continue;
            };
            data.extend([px, px]);
            data.extend(rgba.as_chunks::<4>().0.iter().map(|p| {
                u32::from(p[3]) << 24
                    | u32::from(p[0]) << 16
                    | u32::from(p[1]) << 8
                    | u32::from(p[2])
            }));
        }
        data
    }

    pub fn show(accent: Accent) -> Result<(), Box<dyn std::error::Error>> {
        // GPUI under Wayland has no X11 windows; one under X11 needs DISPLAY.
        if std::env::var_os("DISPLAY").is_none() {
            return Ok(());
        }
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let pid_atom = conn.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
        let icon_atom = conn.intern_atom(false, b"_NET_WM_ICON")?.reply()?.atom;
        let ours = our_windows(&conn, root, pid_atom)?;
        if ours.is_empty() {
            return Ok(());
        }
        let data = icon(accent);
        for w in ours {
            conn.change_property32(PropMode::REPLACE, w, icon_atom, AtomEnum::CARDINAL, &data)?;
        }
        conn.flush()?;
        Ok(())
    }

    /// The windows with this process's `_NET_WM_PID`, which GPUI sets on each of its own: the
    /// root's children and, once a window manager has framed them, their children.
    fn our_windows(
        conn: &impl Connection,
        root: Window,
        pid_atom: u32,
    ) -> Result<Vec<Window>, Box<dyn std::error::Error>> {
        let pid = std::process::id();
        let top = conn.query_tree(root)?.reply()?.children;
        let mut all = top.clone();
        let asked: Vec<_> = top
            .iter()
            .map(|w| conn.query_tree(*w))
            .collect::<Result<_, _>>()?;
        for q in asked {
            if let Ok(r) = q.reply() {
                all.extend(r.children);
            }
        }
        let asked: Vec<_> = all
            .iter()
            .map(|w| conn.get_property(false, *w, pid_atom, AtomEnum::CARDINAL, 0, 1))
            .collect::<Result<_, _>>()?;
        let mut ours = Vec::new();
        for (w, q) in all.iter().zip(asked) {
            let is_ours = q
                .reply()
                .ok()
                .and_then(|r| r.value32().and_then(|mut v| v.next()))
                == Some(pid);
            if is_ours {
                ours.push(*w);
            }
        }
        Ok(ours)
    }
}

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

    #[test]
    fn the_icon_draws_in_the_accent() {
        let px = rgba(Accent::Blue, 64).expect("drawn");
        assert_eq!(px.len(), 64 * 64 * 4);
        // Some of it is the accent's blue, none of it the drawn orange.
        let has = |c: u32| {
            px.as_chunks::<4>().0.iter().any(|p| {
                p[3] == 255 && [p[0], p[1], p[2]] == [(c >> 16) as u8, (c >> 8) as u8, c as u8]
            })
        };
        assert!(Accent::Blue.icon_colours().into_iter().any(has));
        assert!(!Accent::Orange.icon_colours().into_iter().any(has));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn the_icon_draws_as_a_png() {
        let png = png(Accent::Blue, 64).expect("drawn");
        assert!(png.starts_with(b"\x89PNG"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_takes_the_png_as_an_icon() {
        use ::windows::Win32::UI::WindowsAndMessaging::{
            CreateIconFromResourceEx, DestroyIcon, LR_DEFAULTCOLOR,
        };
        let png = png(Accent::Green, 32).expect("drawn");
        // SAFETY: plain data in; the icon is destroyed here.
        let icon =
            unsafe { CreateIconFromResourceEx(&png, true, 0x0003_0000, 32, 32, LR_DEFAULTCOLOR) }
                .expect("an icon");
        unsafe { DestroyIcon(icon) }.expect("destroyed");
    }
}
