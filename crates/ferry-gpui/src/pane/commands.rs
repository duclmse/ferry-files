//! The file commands: new folder, rename, delete, copy, cut, paste, to the other pane, favourites.

use super::*;

impl Pane {
    /// Runs `job` (slow: it touches the device) in the background, saying `doing` meanwhile;
    /// then shows its message (or error) and lists the folder again, telling other panes.
    pub(super) fn work(
        &mut self,
        doing: String,
        job: impl FnOnce() -> Result<Option<String>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.work_then(doing, move || job().map(|m| (m, None)), None, cx);
    }

    /// As `work`, for an action that can be undone (the job says how, when it was done); then
    /// `select` (a path) is selected, when it's there: what was made or renamed.
    #[allow(clippy::type_complexity)]
    pub(super) fn work_then(
        &mut self,
        doing: String,
        job: impl FnOnce() -> Result<(Option<String>, Option<(String, Undo)>), String> + Send + 'static,
        select: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.notice = Some(Notice::Working(doing));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { job() }).await;
            let _ = this.update(cx, |this, cx| {
                let worked = done.is_ok();
                this.notice = match done {
                    Ok((m, undo)) => {
                        if let Some((what, u)) = undo {
                            cx.emit(PaneEvent::Did(what, u));
                        }
                        m.map(Notice::Done)
                    }
                    Err(e) => Some(Notice::Error(e)),
                };
                if let Some(p) = select.filter(|_| worked) {
                    this.selected.clear();
                    this.pending_select = Some(p);
                }
                this.changed(cx);
            });
        })
        .detach();
    }

    /// The folder changed: list it again, and tell the panes that show it.
    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
        cx.emit(PaneEvent::Changed {
            src: self.src.clone(),
            dir: self.path.clone(),
        });
    }

    pub(super) fn start_edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let field = match &edit {
            Edit::NewFolder(f) | Edit::Rename(_, f) => f.clone(),
        };
        let sub = cx.subscribe_in(&field, window, |this, _, ev: &FieldEvent, window, cx| {
            match ev {
                FieldEvent::Submit(text) => this.finish_edit(text.trim().to_string(), cx),
                FieldEvent::Cancel => {
                    this.edit = None;
                    cx.notify();
                }
                FieldEvent::Changed(_) => return,
            }
            // The keys go back to the list.
            this.focus(window);
        });
        window.focus(&field.focus_handle(cx));
        self.edit = Some((edit, sub));
        cx.notify();
    }

    pub(super) fn new_folder(
        &mut self,
        _: &NewFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = "New folder";
        let field = cx.new(|cx| TextField::new(name, 0..name.len(), cx));
        self.start_edit(Edit::NewFolder(field), window, cx);
    }

    pub(super) fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.chosen();
        if chosen.len() > 1 && self.found.is_none() {
            let names = self.all.iter().map(|e| e.name.clone()).collect();
            cx.emit(PaneEvent::RenameMany(chosen, names));
            return;
        }
        let [e] = chosen.as_slice() else {
            return;
        };
        // The name without its extension is selected, to type a new one over it.
        let stem = match e.name.rfind('.') {
            Some(0) | None => e.name.len(),
            Some(i) if e.dir => e.name.len().max(i),
            Some(i) => i,
        };
        let field = cx.new(|cx| TextField::new(&e.name, 0..stem, cx));
        self.start_edit(Edit::Rename(e.path.clone(), field), window, cx);
    }

    pub(super) fn finish_edit(&mut self, name: String, cx: &mut Context<Self>) {
        let Some((edit, _)) = self.edit.take() else {
            return;
        };
        if name.is_empty() {
            cx.notify();
            return;
        }
        if name.contains('/') || name.contains('\\') {
            self.notice = Some(Notice::Error(format!(
                "A name can't have / or \\ in it: {name}"
            )));
            cx.notify();
            return;
        }
        let dev = self.dev.clone();
        match edit {
            Edit::NewFolder(_) => {
                let at = join(&self.path, &name);
                let made = at.clone();
                let src = self.src.clone();
                self.work_then(
                    format!("Making {name}"),
                    move || {
                        dev.mkdir(&at).map_err(|e| e.to_string())?;
                        let u = Undo::Create {
                            src,
                            path: at,
                            folder: true,
                        };
                        Ok((None, Some((format!("New folder {name}"), u))))
                    },
                    Some(made),
                    cx,
                );
            }
            Edit::Rename(path, _) => {
                if basename(&path) == name {
                    cx.notify();
                    return;
                }
                let renamed = join(&dirname(&path), &name);
                let src = self.src.clone();
                self.work_then(
                    format!("Renaming to {name}"),
                    move || {
                        let now = dev.rename(&path, &name).map_err(|e| e.to_string())?;
                        let old = basename(&path).to_string();
                        let what = format!("Renamed {old} to {name}");
                        let u = Undo::Renames {
                            src,
                            items: vec![(now, old)],
                        };
                        Ok((None, Some((what, u))))
                    },
                    Some(renamed),
                    cx,
                );
            }
        }
    }

    pub(super) fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.chosen();
        if !chosen.is_empty() {
            self.notice = Some(Notice::Delete(chosen));
            cx.notify();
        }
    }

    /// Deletes each item in turn, stopping at the first error, as the Tauri app does: on the
    /// computer to the Trash, or where there's none, as on a phone: files backed up first,
    /// folders only when empty (`Device::remove`).
    pub(super) fn delete_now(&mut self, items: Vec<Entry>, cx: &mut Context<Self>) {
        let (dev, mac, place) = (self.dev.clone(), self.src == "mac", self.label.clone());
        let src = self.src.clone();
        let n = items.len();
        self.work_then(
            format!("Deleting {n} {}", if n == 1 { "item" } else { "items" }),
            move || {
                let mut trashed = 0;
                // What was deleted with a backup can be put back (what went to the Trash comes
                // back from there).
                let mut gone: Vec<(String, bool, Option<String>)> = vec![];
                for e in &items {
                    if mac && dev.trash(&e.path).map_err(|e| e.to_string())? {
                        trashed += 1;
                        continue;
                    }
                    let b = dev.remove(&e.path).map_err(|e| e.to_string())?;
                    gone.push((e.path.clone(), e.dir, b));
                }
                let what = match items.as_slice() {
                    [e] => e.name.clone(),
                    _ => format!("{n} items"),
                };
                let backed = gone.iter().any(|g| g.2.is_some());
                let note = if trashed == n {
                    format!("Moved {what} to the {}.", trash_name())
                } else if backed {
                    format!(
                        "Deleted {what} from {place}. Backups are kept on {}.",
                        platform::COMPUTER
                    )
                } else {
                    format!("Deleted {what} from {place}.")
                };
                let undo = (!gone.is_empty()).then(|| {
                    (
                        format!("Deleted {what} from {place}"),
                        Undo::Delete { src, items: gone },
                    )
                });
                Ok((Some(note), undo))
            },
            None,
            cx,
        );
    }

    pub(super) fn paths(&self) -> Vec<String> {
        self.chosen().into_iter().map(|e| e.path).collect()
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::Clip {
                paths,
                moving: false,
            });
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::Clip {
                paths,
                moving: true,
            });
        }
    }

    pub(super) fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Paste);
    }

    pub(super) fn copy_to_other(
        &mut self,
        _: &CopyToOther,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::ToOther {
                paths,
                moving: false,
            });
        }
    }

    pub(super) fn move_to_other(
        &mut self,
        _: &MoveToOther,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::ToOther {
                paths,
                moving: true,
            });
        }
    }

    /// Asks before deleting the selection with no backup: only the computer's files.
    pub(super) fn delete_forever(
        &mut self,
        _: &DeleteForever,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.src != "mac" {
            self.tell(
                "Only the computer's files can be deleted permanently: phones and servers keep a backup.".into(),
                true,
                cx,
            );
            return;
        }
        let chosen = self.chosen();
        if !chosen.is_empty() {
            self.notice = Some(Notice::DeleteForever(chosen));
            cx.notify();
        }
    }

    pub(super) fn delete_forever_now(&mut self, items: Vec<Entry>, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        let n = items.len();
        self.work(
            format!("Deleting {n} {}", if n == 1 { "item" } else { "items" }),
            move || {
                for e in &items {
                    dev.remove_forever(&e.path).map_err(|e| e.to_string())?;
                }
                Ok(Some(match items.as_slice() {
                    [e] => format!("Deleted {} permanently.", e.name),
                    _ => format!("Deleted {n} items permanently."),
                }))
            },
            cx,
        );
    }

    /// Adds the selected folder (or, with none, the folder shown) to the Favourites.
    pub(super) fn add_fav(&mut self, _: &AddFav, _: &mut Window, cx: &mut Context<Self>) {
        if self.src != "mac" {
            return;
        }
        let path = match self.chosen().as_slice() {
            [e] if e.dir => e.path.clone(),
            _ => self.path.clone(),
        };
        cx.emit(PaneEvent::AddFav(path));
    }

    /// Opens the selected folder in a new tab.
    pub(super) fn open_in_tab(&mut self, _: &OpenInTab, _: &mut Window, cx: &mut Context<Self>) {
        if let [e] = self.chosen().as_slice() {
            if e.dir {
                cx.emit(PaneEvent::OpenTab(e.path.clone()));
            }
        }
    }
}
