//! Drag and drop: items dragged from a pane, and files from the system's file manager.

use super::*;

impl Pane {
    /// What dragging item `i` takes: the items picked, when it's one of them, else it alone (as
    /// when a folder joined on its row is what's picked).
    pub(super) fn dragged(&self, i: usize) -> Dragged {
        let items = if self.selected.contains(&i) && self.joined_pick().is_none() {
            self.chosen_whole()
        } else {
            self.entries.get(i).cloned().into_iter().collect()
        };
        let folders = !items.is_empty() && items.iter().all(|e| e.dir);
        let paths = items.into_iter().map(|e| e.path).collect();
        Dragged {
            src: self.src.clone(),
            paths,
            folders,
        }
    }

    /// Items dropped into `dir` (here, or a folder in it): moved on the same device, else copied.
    /// On the Mac ⌥ copies and ⌘ moves; elsewhere Ctrl copies and Shift moves, as in File
    /// Explorer.
    pub(super) fn dropped(
        &mut self,
        d: &Dragged,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if d.src == self.src && into_themselves(&d.paths, &dir) {
            return;
        }
        let m = window.modifiers();
        let (copy, mv) = if cfg!(target_os = "macos") {
            (m.alt, m.platform)
        } else {
            (m.control, m.shift)
        };
        // An archive is as another device: into or out of it, they're copied.
        let near = d.src == self.src && d.paths.iter().all(|p| archive(p) == archive(&dir));
        let moving = !copy && (mv || near);
        cx.emit(PaneEvent::Drop {
            src: d.src.clone(),
            paths: d.paths.clone(),
            to_dir: dir,
            moving,
        });
    }

    /// Files dropped from the system's file manager: copied here.
    pub(super) fn dropped_outside(&mut self, paths: &gpui::ExternalPaths, cx: &mut Context<Self>) {
        let here = self.path.clone();
        self.dropped_outside_into(paths, here, cx)
    }

    /// Files dropped from the system's file manager: copied into `dir`.
    pub(super) fn dropped_outside_into(
        &mut self,
        paths: &gpui::ExternalPaths,
        dir: String,
        cx: &mut Context<Self>,
    ) {
        let paths: Vec<String> = paths
            .paths()
            .iter()
            .map(|p| ferry_core::platform::app_path(p))
            .collect();
        if paths.is_empty() {
            return;
        }
        // Dragged out of Ferry and back: copied as any other files are, but not into the
        // folder they're in.
        if crate::drag_out::coming_back() && self.src == "pc" && into_themselves(&paths, &dir) {
            return;
        }
        cx.emit(PaneEvent::Drop {
            src: "pc".into(),
            paths,
            to_dir: dir,
            moving: false,
        });
    }
}

/// The archive `path` is in.
fn archive(path: &str) -> Option<&str> {
    ferry_core::inside::split(path).map(|x| x.0)
}

/// Whether `dir` is one of the folders in `paths`, in one, or the folder they're in: what they
/// aren't dropped into.
fn into_themselves(paths: &[String], dir: &str) -> bool {
    paths
        .iter()
        .any(|p| dir == p || dir.starts_with(&format!("{p}/")) || dirname(p) == dir)
}

/// Items dragged from a pane: what's on the move, and its picture under the pointer.
#[derive(Clone)]
pub struct Dragged {
    pub src: String,
    pub paths: Vec<String>,
    /// All folders, as the list they're dragged from has them: a phone's or server's can't be
    /// looked at again without asking it.
    pub folders: bool,
}

impl Dragged {
    /// Whether these are folders, all of them: what Favourites takes. The computer's are looked
    /// at, in case one changed since it was listed.
    pub fn all_folders(&self) -> bool {
        !self.paths.is_empty()
            && if self.src == "pc" {
                self.paths.iter().all(|p| platform::native(p).is_dir())
            } else {
                self.folders
            }
    }
}

/// Whether the drag on now holds only folders: set as items start to be dragged,
/// so what takes only folders (Favourites) shows itself for them, not for every drag (an
/// edge being resized). GPUI doesn't say what's dragged. Cleared as any drag ends.
pub struct FolderDrag(pub bool);

impl gpui::Global for FolderDrag {}

/// Whether folders (and nothing else) are being dragged now.
pub fn folder_dragging(cx: &App) -> bool {
    cx.has_active_drag() && cx.try_global::<FolderDrag>().is_some_and(|g| g.0)
}

/// Esc while something is dragged: the drag ends where it is, dropping nothing. A size being
/// dragged (an edge) stays as it was dragged to, as when let go. True when there was one.
pub fn cancel_drag(e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
    if e.keystroke.key != "escape" || !cx.has_active_drag() {
        return false;
    }
    cx.stop_active_drag(window);
    cx.set_global(FolderDrag(false));
    crate::drag_out::ended(cx);
    window.dispatch_action(Box::new(crate::split::Remember), cx);
    cx.stop_propagation();
    window.refresh();
    true
}

/// The dragged items' view, marking whether they are folders, all of them.
pub(in crate::pane) fn start_drag(
    d: &Dragged,
    at: Point<Pixels>,
    cx: &mut App,
) -> Entity<crate::widgets::NearPointer> {
    let folder = d.all_folders();
    cx.set_global(FolderDrag(folder));
    crate::drag_out::started(d, cx);
    if folder {
        cx.refresh_windows();
    }
    crate::widgets::near_pointer(d.clone(), at, cx)
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let words = match self.paths.as_slice() {
            [one] => basename(one).to_string(),
            many => format!("{} items", many.len()),
        };
        div()
            .px_2()
            .py_1()
            .rounded(crate::theme::size::r8())
            .bg(t.overlay)
            .shadow(t.floating())
            .border_1()
            .border_color(t.accent)
            .text_color(t.text)
            .child(words)
    }
}
