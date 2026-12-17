//! Drag and drop: items dragged from a pane, and files from the system's file manager.

use super::*;

impl Pane {
    /// What dragging item `i` takes: the items picked, when it's one of them, else it alone.
    pub(super) fn dragged(&self, i: usize) -> Dragged {
        let paths = if self.selected.contains(&i) {
            self.chosen_paths()
        } else {
            self.entries
                .get(i)
                .map(|e| vec![e.path.clone()])
                .unwrap_or_default()
        };
        Dragged {
            src: self.src.clone(),
            paths,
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
        // Not into one of the dragged folders, nor into the folder they're already in.
        if d.src == self.src
            && d.paths
                .iter()
                .any(|p| dir == *p || dir.starts_with(&format!("{p}/")) || dirname(p) == dir)
        {
            return;
        }
        let m = window.modifiers();
        let (copy, mv) = if cfg!(target_os = "macos") {
            (m.alt, m.platform)
        } else {
            (m.control, m.shift)
        };
        let moving = !copy && (mv || d.src == self.src);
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
        cx.emit(PaneEvent::Drop {
            src: "pc".into(),
            paths,
            to_dir: dir,
            moving: false,
        });
    }
}

/// Items dragged from a pane: what's on the move, and its picture under the pointer.
#[derive(Clone)]
pub struct Dragged {
    pub src: String,
    pub paths: Vec<String>,
}

impl Dragged {
    /// Whether these are folders of the computer's, all of them: what Favourites takes.
    pub fn all_folders(&self) -> bool {
        self.src == "pc"
            && !self.paths.is_empty()
            && self.paths.iter().all(|p| platform::native(p).is_dir())
    }
}

/// Whether the drag on now holds a folder of the computer's: set as items start to be dragged,
/// so what takes only folders (Favourites) shows itself for them, not for every drag (an
/// edge being resized). GPUI doesn't say what's dragged. Cleared as any drag ends.
pub struct FolderDrag(pub bool);

impl gpui::Global for FolderDrag {}

/// Whether a folder of the computer's is being dragged now.
pub fn folder_dragging(cx: &App) -> bool {
    cx.has_active_drag() && cx.try_global::<FolderDrag>().is_some_and(|g| g.0)
}

/// The dragged items' view, marking whether a folder of the computer's is among them.
pub(in crate::pane) fn start_drag(d: &Dragged, cx: &mut App) -> Entity<Dragged> {
    let folder = d.all_folders();
    cx.set_global(FolderDrag(folder));
    if folder {
        cx.refresh_windows();
    }
    cx.new(|_| d.clone())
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
