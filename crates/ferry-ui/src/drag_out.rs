//! Items dragged out of the window, to another app (a browser's upload, File Explorer, Finder):
//! the computer's own files only, as the system hands on files at their paths on the disk. A
//! phone's or server's file, or one inside an archive, isn't offered.
//!
//! - macOS and Wayland: GPUI starts the system's drag itself when a drag leaves the window,
//!   with the files `payload` gives (`DragsOut::drags_out` on what's dragged).
//! - Windows: GPUI doesn't, so `follow` watches for a drag of a pane's items leaving the window
//!   and starts one with the shell's own data object (`SHDoDragDrop`), as File Explorer's.
//! - X11: neither; the drag stays in the window.
//!
//! Files are only ever offered to copy: a move taken by another app would delete them without
//! the backup every delete makes (`Device::remove`).

use crate::pane::Dragged;
use ferry_core::{inside, platform};
use gpui::{App, ExternalDragPayload, FileDragPaths};
use std::path::PathBuf;

/// The files `d` holds as the system takes them, each with whether it's a folder: none unless
/// all of them are the computer's own and still there.
pub fn files(d: &Dragged) -> Option<Vec<(PathBuf, bool)>> {
    if d.src != "pc" || d.paths.is_empty() {
        return None;
    }
    d.paths
        .iter()
        .map(|p| {
            if inside::is_inside(p) {
                return None;
            }
            let native = platform::native(p);
            let meta = std::fs::metadata(&native).ok()?;
            Some((native, meta.is_dir()))
        })
        .collect()
}

/// What GPUI hands the system for `d`, when it can be dragged out.
pub fn payload(d: &Dragged) -> Option<ExternalDragPayload> {
    files(d).map(|f| ExternalDragPayload::Files(FileDragPaths::new(f)))
}

/// `.drags_out()`, after `.on_drag` with a pane's `Dragged`: the files go on to another app when
/// the drag leaves the window (where GPUI does that, macOS and Wayland).
pub trait DragsOut: gpui::StatefulInteractiveElement + Sized {
    fn drags_out(self) -> Self {
        self.external_drag_payload(|d: &Dragged, _, _| payload(d))
    }
}

impl<T: gpui::StatefulInteractiveElement> DragsOut for T {}

/// The pane's items being dragged now, kept as the drag starts: GPUI doesn't say what's
/// dragged. Cleared as any drag ends.
pub struct Dragging(pub Option<Dragged>);

impl gpui::Global for Dragging {}

/// Keeps what's being dragged, for `follow` to drag out.
pub fn started(d: &Dragged, cx: &mut App) {
    cx.set_global(Dragging(Some(d.clone())));
}

/// The drag ended (let go anywhere).
pub fn ended(cx: &mut App) {
    if cx.try_global::<Dragging>().is_some_and(|g| g.0.is_some()) {
        cx.set_global(Dragging(None));
    }
}

/// Whether files dropped on a window now are the ones dragged out of Ferry, come back: then a
/// pane doesn't copy them into the folder they're in.
pub fn coming_back() -> bool {
    #[cfg(windows)]
    {
        win::ON.load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Watches for a pane's items dragged past the window's edge with the button held, and drags
/// them on to other apps from there (Windows: elsewhere GPUI does it). Drawn once in a window.
pub fn follow() -> impl gpui::IntoElement {
    use gpui::Styled;
    gpui::canvas(
        |_, _, _| {},
        |_, _, _window, _| {
            #[cfg(windows)]
            _window.on_mouse_event(win::moved);
        },
    )
    .absolute()
    .size_full()
}

#[cfg(windows)]
mod win {
    use super::*;
    use gpui::{DispatchPhase, MouseButton, MouseMoveEvent, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
    use windows::Win32::System::Ole::{DROPEFFECT_COPY, IDropSource};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        BHID_DataObject, SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName,
    };
    use windows::core::PCWSTR;

    /// A drag out of Ferry is on.
    pub(super) static ON: AtomicBool = AtomicBool::new(false);

    pub(super) fn moved(
        e: &MouseMoveEvent,
        phase: DispatchPhase,
        window: &mut Window,
        cx: &mut App,
    ) {
        if phase != DispatchPhase::Bubble
            || e.pressed_button != Some(MouseButton::Left)
            || !cx.has_active_drag()
        {
            return;
        }
        let room = window.viewport_size();
        let p = e.position;
        let inside =
            p.x >= gpui::px(0.) && p.y >= gpui::px(0.) && p.x < room.width && p.y < room.height;
        if inside {
            return;
        }
        let Some(files) = cx
            .try_global::<Dragging>()
            .and_then(|g| g.0.as_ref())
            .and_then(files)
        else {
            return;
        };
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        cx.set_global(Dragging(None));
        cx.set_global(crate::pane::FolderDrag(false));
        cx.stop_active_drag(window);
        // Run from the app's own loop, not inside this event: the drag runs a loop of its own
        // until the files are let go, and the window's events then come through GPUI again,
        // which can't take them while it's handing on this one.
        cx.spawn(async move |_| {
            ON.store(true, Ordering::Relaxed);
            let paths: Vec<PathBuf> = files.into_iter().map(|(p, _)| p).collect();
            if let Err(e) = drag(hwnd, &paths) {
                eprintln!("Couldn't drag the files out: {e}");
            }
            ON.store(false, Ordering::Relaxed);
        })
        .detach();
    }

    fn hwnd(window: &Window) -> Option<HWND> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        }
    }

    /// The shell's data object for the files, as File Explorer drags them (with their icons),
    /// offered to copy, and the drag until they're let go.
    fn drag(hwnd: HWND, paths: &[PathBuf]) -> windows::core::Result<()> {
        let mut ids: Vec<*mut ITEMIDLIST> = Vec::with_capacity(paths.len());
        let done = (|| {
            for p in paths {
                let wide: Vec<u16> = p.as_os_str().encode_wide_nul();
                let mut id = std::ptr::null_mut();
                unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut id, 0, None)? };
                ids.push(id);
            }
            let list: Vec<*const ITEMIDLIST> = ids.iter().map(|&i| i as *const _).collect();
            let items = unsafe { SHCreateShellItemArrayFromIDLists(&list)? };
            let data: IDataObject = unsafe { items.BindToHandler(None, &BHID_DataObject)? };
            unsafe { SHDoDragDrop(Some(hwnd), &data, None::<&IDropSource>, DROPEFFECT_COPY)? };
            Ok(())
        })();
        for id in ids {
            unsafe { CoTaskMemFree(Some(id as *const _)) };
        }
        done
    }

    trait WideNul {
        fn encode_wide_nul(&self) -> Vec<u16>;
    }

    impl WideNul for std::ffi::OsStr {
        fn encode_wide_nul(&self) -> Vec<u16> {
            use std::os::windows::ffi::OsStrExt;
            self.encode_wide().chain(std::iter::once(0)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dragged(src: &str, paths: Vec<String>) -> Dragged {
        Dragged {
            src: src.into(),
            paths,
            folders: false,
        }
    }

    #[test]
    fn only_the_computers_own_files_go_out() {
        let dir = std::env::temp_dir().join(format!("ferry-drag-out-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        let top = platform::app_path(&dir);
        let (file, folder) = (format!("{top}/a.txt"), format!("{top}/folder"));
        assert_eq!(
            files(&dragged("pc", vec![file.clone(), folder.clone()])),
            Some(vec![(dir.join("a.txt"), false), (dir.join("folder"), true)])
        );
        assert!(matches!(
            payload(&dragged("pc", vec![file.clone()])),
            Some(ExternalDragPayload::Files(f)) if f.entries() == [(dir.join("a.txt"), false)]
        ));
        // A phone's, one in an archive, one that's gone, or none: nothing goes out, as the
        // system takes files on the disk only.
        assert_eq!(files(&dragged("phone", vec![file.clone()])), None);
        assert_eq!(
            files(&dragged("pc", vec![format!("{top}/b.zip!/c.txt")])),
            None
        );
        assert_eq!(
            files(&dragged("pc", vec![file, format!("{top}/gone.txt")])),
            None
        );
        assert_eq!(files(&dragged("pc", vec![])), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
