//! The browse dialog's changes to what's listed: a new folder, a new name, the Trash, and the
//! menu they're in.

use super::Browse;
use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::Theme;
use crate::widgets::{danger_menu_item, icon, menu_box, menu_item, separator};
use ferry_core::device;
use ferry_core::platform;
use gpui::StatefulInteractiveElement as _;
use gpui::{
    AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Styled,
    Subscription, Window, anchored, deferred, div,
};

/// A name being typed over the list.
pub(super) struct Edit {
    what: What,
    pub(super) field: Entity<TextField>,
    _sub: Subscription,
}

#[derive(Clone)]
enum What {
    NewFolder,
    /// The item renamed (an app path).
    Rename(String),
}

/// Why `name` can't be a name here, if it can't.
fn bad_name(name: &str) -> Option<&'static str> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        Some("Give it a name, without / or \\.")
    } else {
        None
    }
}

impl Browse {
    fn start_edit(
        &mut self,
        what: What,
        text: &str,
        chosen: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = cx.new(|cx| {
            let mut f = TextField::new(text, chosen, cx);
            f.set_in_row();
            f
        });
        let sub = cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(n) => this.edit_done(n.trim().to_string(), cx),
            FieldEvent::Cancel => {
                this.edit = None;
                this.focus_first = true;
                cx.notify();
            }
            FieldEvent::Changed(_) => {}
        });
        window.focus(&field.focus_handle(cx), cx);
        self.edit = Some(Edit {
            what,
            field,
            _sub: sub,
        });
        self.menu = None;
        self.typing_path = false;
        cx.notify();
    }

    /// New folder: a name to type over the list, "New folder" chosen to be typed over.
    pub(super) fn start_new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dir == "/" {
            return;
        }
        let name = "New folder";
        self.start_edit(What::NewFolder, name, 0..name.len(), window, cx);
    }

    /// Rename: the one item picked gets a new name typed over the list, its name up to the
    /// extension chosen to be typed over.
    pub(super) fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let one = match self.picked.iter().collect::<Vec<_>>().as_slice() {
            &[&i] => self.entries.get(i).cloned(),
            _ => None,
        };
        let Some(e) = one else {
            return;
        };
        let stem = if e.dir {
            e.name.len()
        } else {
            e.name.rfind('.').filter(|&i| i > 0).unwrap_or(e.name.len())
        };
        self.start_edit(What::Rename(e.path.clone()), &e.name, 0..stem, window, cx);
    }

    /// The name typed: the folder made, or the item renamed, and picked.
    fn edit_done(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(what) = self.edit.as_ref().map(|e| e.what.clone()) else {
            return;
        };
        if let Some(why) = bad_name(&name) {
            self.error = Some(why.into());
            cx.notify();
            return;
        }
        let done = match &what {
            What::NewFolder => {
                let path = device::join(&self.dir, &name);
                if platform::native(&path).exists() {
                    Err(format!("“{name}” is here already."))
                } else {
                    self.dev
                        .mkdir(&path)
                        .map(|()| path)
                        .map_err(|e| format!("Couldn't make “{name}”: {e}"))
                }
            }
            What::Rename(path) if device::basename(path) == name => Ok(path.clone()),
            What::Rename(path) => self
                .dev
                .rename(path, &name)
                .map_err(|e| format!("Couldn't rename it “{name}”: {e}")),
        };
        match done {
            Ok(path) => {
                self.edit = None;
                self.error = None;
                self.focus_first = true;
                self.pick_next = vec![path];
                self.relist(cx);
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    /// Moves what's picked to the Trash, off the UI thread: Windows' shell runs the thread's
    /// message loop meanwhile, which GPUI can't take in the middle of an update.
    pub(super) fn trash_picked(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<(String, String)> = self
            .picked
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .map(|e| (e.path.clone(), e.name.clone()))
            .collect();
        self.menu = None;
        if paths.is_empty() {
            return;
        }
        // Not picked any more, so a second press doesn't ask for the same again.
        self.picked.clear();
        self.anchor = None;
        cx.notify();
        let dev = self.dev.clone();
        let work = cx.background_executor().spawn(async move {
            let mut failed = None;
            let mut went = vec![];
            for (p, name) in paths {
                match dev.trash(&p) {
                    Ok(true) => went.push(p),
                    Ok(false) => failed = Some(format!("There's no Trash for “{name}”.")),
                    Err(e) => failed = Some(format!("Couldn't move “{name}” to the Trash: {e}")),
                }
            }
            (went, failed)
        });
        cx.spawn(async move |this, cx| {
            let (went, failed) = work.await;
            let _ = this.update(cx, |this, cx| {
                if !went.is_empty() {
                    this.trashed = went;
                }
                this.error_next = failed;
                this.relist(cx);
            });
        })
        .detach();
    }

    /// ⌘Z: what the last Move to Trash took is put back, and picked.
    pub(super) fn put_back(&mut self, cx: &mut Context<Self>) {
        let items = std::mem::take(&mut self.trashed);
        if items.is_empty() {
            return;
        }
        let work = cx.background_executor().spawn(async move {
            let mut back = vec![];
            let mut failed = None;
            for p in items.into_iter().rev() {
                match platform::put_back(&platform::native(&p)) {
                    Ok(()) => back.push(p),
                    Err(e) => {
                        failed.get_or_insert(e);
                    }
                }
            }
            (back, failed)
        });
        cx.spawn(async move |this, cx| {
            let (back, failed) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.error_next = failed;
                this.pick_next = back;
                this.relist(cx);
            });
        })
        .detach();
    }

    /// The new folder's or new name's field, at the top of the list.
    pub(super) fn edit_row(&self, t: Theme) -> Option<impl IntoElement> {
        let e = self.edit.as_ref()?;
        let i = match e.what {
            What::NewFolder => Icon::FolderPlus,
            What::Rename(_) => Icon::Rename,
        };
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .h(gpui::px(crate::theme::size::row()))
                .child(icon(i, t.accent))
                .child(crate::text_field::in_row(e.field.clone())),
        )
    }

    /// The right-click menu: for the items picked, or for the folder shown.
    pub(super) fn menu_view(&self, t: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, on_items) = self.menu?;
        let me = cx.entity().downgrade();
        let act = move |f: fn(&mut Browse, &mut Window, &mut Context<Browse>)| {
            let me = me.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                let _ = me.update(cx, |this, cx| {
                    this.menu = None;
                    f(this, window, cx);
                    cx.notify();
                });
            }
        };
        let show_in = format!("Show in {}", platform::FILE_MANAGER);
        let mut m = menu_box(t);
        if on_items && !self.picked.is_empty() {
            let picked: Vec<_> = self
                .picked
                .iter()
                .filter_map(|&i| self.entries.get(i).cloned())
                .collect();
            let one = picked.len() == 1;
            let folder = picked.first().filter(|e| one && e.dir).cloned();
            if let Some(f) = folder {
                let me = cx.entity().downgrade();
                m = m.child(menu_item(
                    "bm-open",
                    Icon::Folder,
                    "Open",
                    "⌘↓",
                    true,
                    t,
                    move |_, _, cx| {
                        let _ = me.update(cx, |this, cx| {
                            this.menu = None;
                            this.open(f.path.clone(), cx);
                        });
                    },
                ));
            }
            let reveal = picked.first().map(|e| platform::native(&e.path));
            m = m
                .child(menu_item(
                    "bm-reveal",
                    Icon::OpenOut,
                    show_in,
                    "",
                    true,
                    t,
                    move |_, _, cx| {
                        if let Some(p) = &reveal {
                            cx.reveal_path(p);
                        }
                    },
                ))
                .child(separator(t))
                .child(menu_item(
                    "bm-rename",
                    Icon::Rename,
                    "Rename…",
                    "F2",
                    one,
                    t,
                    act(Browse::start_rename),
                ))
                .child(separator(t))
                .child(danger_menu_item(
                    "bm-trash",
                    Icon::Trash,
                    "Move to Trash",
                    "⌘⌫",
                    true,
                    t,
                    act(|this, _, cx| this.trash_picked(cx)),
                ));
        } else {
            let hidden = super::view().hidden;
            let here = platform::native(&self.dir);
            let real = self.dir != "/";
            m = m
                .child(menu_item(
                    "bm-new-folder",
                    Icon::FolderPlus,
                    "New folder",
                    "⇧⌘N",
                    real,
                    t,
                    act(Browse::start_new_folder),
                ))
                .child(separator(t))
                .child(menu_item(
                    "bm-hidden",
                    Icon::Eye,
                    if hidden {
                        "Hide hidden files"
                    } else {
                        "Show hidden files"
                    },
                    "⇧⌘.",
                    true,
                    t,
                    act(|this, _, cx| this.set_view(|v| v.hidden = !v.hidden, cx)),
                ))
                .child(menu_item(
                    "bm-refresh",
                    Icon::Refresh,
                    "List it again",
                    "",
                    true,
                    t,
                    act(|this, _, cx| this.relist(cx)),
                ))
                .child(separator(t))
                .child(menu_item(
                    "bm-reveal",
                    Icon::OpenOut,
                    show_in,
                    "",
                    real,
                    t,
                    move |_, _, cx| cx.reveal_path(&here),
                ));
        }
        Some(
            deferred(
                anchored().position(at).snap_to_window().child(
                    m.id("browse-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(2),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::bad_name;

    #[test]
    fn a_name_needs_letters_and_no_slashes() {
        assert!(bad_name("").is_some());
        assert!(bad_name("..").is_some());
        assert!(bad_name("a/b").is_some());
        assert!(bad_name("a\\b").is_some());
        assert!(bad_name("New folder").is_none());
    }
}
