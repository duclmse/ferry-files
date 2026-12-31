//! The file commands: new folder, rename, delete, copy, cut, paste, to the other pane, favourites.

use super::*;

/// The archive all of `items` are in, when it's one.
fn one_zip(items: &[Entry]) -> Option<String> {
    let zip = |e: &Entry| ferry_core::inside::split(&e.path).map(|x| x.0.to_string());
    let first = zip(items.first()?)?;
    let same = items.iter().all(|e| zip(e).as_ref() == Some(&first));
    same.then_some(first)
}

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
        self.work_after(doing, job, select, |_, _| {}, cx);
    }

    /// As `work`, for a job that changes nothing in the folder (opening a file): no relisting.
    pub(super) fn work_quiet(
        &mut self,
        doing: String,
        job: impl FnOnce() -> Result<Option<String>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.work_run(
            doing,
            move || job().map(|m| (m, None)),
            None,
            |_, _, _| {},
            false,
            cx,
        );
    }

    /// As `work_then`, then `after` runs here when the job worked.
    #[allow(clippy::type_complexity)]
    pub(super) fn work_after(
        &mut self,
        doing: String,
        job: impl FnOnce() -> Result<(Option<String>, Option<(String, Undo)>), String> + Send + 'static,
        select: Option<String>,
        after: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let after = move |this: &mut Self, worked, cx: &mut Context<Self>| {
            if worked {
                after(this, cx)
            }
        };
        self.work_run(doing, job, select, after, true, cx);
    }

    /// As `work_after`, `after` running whether the job worked or not (it's told which).
    #[allow(clippy::type_complexity)]
    pub(super) fn work_either(
        &mut self,
        doing: String,
        job: impl FnOnce() -> Result<(Option<String>, Option<(String, Undo)>), String> + Send + 'static,
        select: Option<String>,
        after: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.work_run(doing, job, select, after, true, cx);
    }

    #[allow(clippy::type_complexity)]
    pub(super) fn work_run(
        &mut self,
        doing: String,
        job: impl FnOnce() -> Result<(Option<String>, Option<(String, Undo)>), String> + Send + 'static,
        select: Option<String>,
        after: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
        relist: bool,
        cx: &mut Context<Self>,
    ) {
        // The folder the job was started in: if the pane moves on before it's done, that's the
        // one that changed.
        let dir = (self.src.clone(), self.path.clone());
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
                    this.pick_none();
                    this.pending_select = Some(p);
                }
                after(this, worked, cx);
                if relist {
                    this.changed_in(dir, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Shows the work just started as counted by `meter`, with Stop, while it's on: the count is
    /// drawn again a few times a second until the work is done.
    pub(super) fn counting(&mut self, doing: String, meter: Arc<Meter>, cx: &mut Context<Self>) {
        self.notice = Some(Notice::Counting(doing, meter.clone()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                let on = this.update(cx, |this, cx| {
                let on =
                    matches!(&this.notice, Some(Notice::Counting(_, m)) if Arc::ptr_eq(m, &meter));
                if on {
                    cx.notify();
                }
                on
            });
                if !matches!(on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The folder changed: list it again, and tell the panes that show it.
    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        let dir = (self.src.clone(), self.path.clone());
        self.changed_in(dir, cx);
    }

    /// As `changed`, for the folder `dir` (device, path) the work was done in: the other panes
    /// are told that one, though this pane may be somewhere else by now.
    fn changed_in(&mut self, dir: (String, String), cx: &mut Context<Self>) {
        self.load(cx);
        cx.emit(PaneEvent::Changed {
            src: dir.0,
            dir: dir.1,
        });
    }

    pub(super) fn start_edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let field = match &edit {
            Edit::NewFolder(f) | Edit::NewFile(f) | Edit::Rename(_, f) => f.clone(),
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
            this.focus(window, cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        self.edit = Some((edit, sub));
        cx.notify();
    }

    /// Whether this is a Search tab, said when asked to make or paste something in it: its
    /// results aren't a folder to put things in.
    fn no_folder_here(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_search() {
            return false;
        }
        self.tell(
            "Search results aren't a folder: open a folder to make or paste things there.".into(),
            true,
            cx,
        );
        true
    }

    /// Whether the folder shown is in an archive that can only be read, said when asked to change
    /// something in it.
    fn is_fixed(&mut self, cx: &mut Context<Self>) -> bool {
        let why = ferry_core::inside::fixed(&self.path);
        if let Some(why) = why {
            self.tell(why.into(), true, cx);
        }
        why.is_some()
    }

    pub(super) fn new_folder(
        &mut self,
        _: &NewFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.no_folder_here(cx) || self.is_fixed(cx) {
            return;
        }
        let name = "New folder";
        let field = cx.new(|cx| {
            let mut f = TextField::new(name, 0..name.len(), cx);
            f.set_in_row();
            f
        });
        self.start_edit(Edit::NewFolder(field), window, cx);
    }

    pub(super) fn new_text_file(
        &mut self,
        _: &NewTextFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.no_folder_here(cx) || self.is_fixed(cx) {
            return;
        }
        let name = "notes.txt";
        let field = cx.new(|cx| {
            let mut f = TextField::new(name, 0..5, cx);
            f.set_in_row();
            f
        });
        self.start_edit(Edit::NewFile(field), window, cx);
    }

    /// Find and replace in names (⌥⌘F, ⌘R): in what's picked when that's several items, else in
    /// everything shown, with the filter's words (when they aren't a pattern) to find.
    pub(super) fn replace_names(
        &mut self,
        _: &ReplaceNames,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.found.is_some() {
            self.tell(
                "Replace in names works in one folder: clear the search first.".into(),
                true,
                cx,
            );
            return;
        }
        let chosen = self.chosen();
        let items = if chosen.len() > 1 {
            chosen
        } else {
            self.entries.clone()
        };
        if items.is_empty() {
            return;
        }
        if self.is_fixed(cx) {
            return;
        }
        let words = self.filter_text.trim();
        let find = if words.contains(['*', '?']) {
            String::new()
        } else {
            words.to_string()
        };
        let names = self.all.iter().map(|e| e.name.clone()).collect();
        cx.emit(PaneEvent::RenameMany(items, names, find));
    }

    pub(super) fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_fixed(cx) {
            return;
        }
        let chosen = self.chosen();
        if chosen.len() > 1 && self.found.is_none() {
            let names = self.all.iter().map(|e| e.name.clone()).collect();
            cx.emit(PaneEvent::RenameMany(chosen, names, String::new()));
            return;
        }
        let [e] = chosen.as_slice() else {
            return;
        };
        let e = e.clone();
        self.rename_entry(&e, window, cx);
    }

    /// A field in place of `e`'s name, to type a new one: the name without its extension is
    /// selected, to type over it.
    pub(super) fn rename_entry(&mut self, e: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let stem = match e.name.rfind('.') {
            Some(0) | None => e.name.len(),
            Some(i) if e.dir => e.name.len().max(i),
            Some(i) => i,
        };
        let field = cx.new(|cx| {
            let mut f = TextField::new(&e.name, 0..stem, cx);
            f.set_in_row();
            f
        });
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
        self.finish_edit_in(edit, name, self.path.clone(), cx);
    }

    /// Makes or renames what `edit` says, in `folder`.
    fn finish_edit_in(&mut self, edit: Edit, name: String, folder: String, cx: &mut Context<Self>) {
        let (dev, me) = (self.dev.clone(), cx.entity().downgrade());
        let at = match &edit {
            Edit::Rename(path, _) => path.clone(),
            _ => folder.clone(),
        };
        let same = matches!(&edit, Edit::Rename(path, _) if basename(path) == name);
        let edit = std::rc::Rc::new(std::cell::RefCell::new(Some(edit)));
        let (e2, n2, f2) = (edit.clone(), name.clone(), folder.clone());
        let go = move |cx: &mut App| {
            let Some(edit) = e2.borrow_mut().take() else {
                return;
            };
            let _ = me.update(cx, |this, cx| this.finish_edit_in(edit, n2, f2, cx));
        };
        if !same && crate::ask::signed::first(&[(dev.clone(), at)], cx, go) {
            cx.notify();
            return;
        }
        let Some(edit) = edit.borrow_mut().take() else {
            return;
        };
        match edit {
            Edit::NewFolder(_) => {
                let at = join(&folder, &name);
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
            Edit::NewFile(_) => {
                let at = join(&folder, &name);
                let src = self.src.clone();
                self.notice = Some(Notice::Working(format!("Making {name}")));
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let path = at.clone();
                    // `create`: refused when something has that name already.
                    let done = cx
                        .background_executor()
                        .spawn(async move { dev.write(&path, b"", None, true) })
                        .await;
                    let _ = this.update(cx, |this, cx| match done {
                        Ok(_) => {
                            this.notice = None;
                            let u = Undo::Create {
                                src,
                                path: at.clone(),
                                folder: false,
                            };
                            cx.emit(PaneEvent::Did(format!("New file {name}"), u));
                            this.pick_none();
                            this.pending_select = Some(at.clone());
                            this.changed(cx);
                            this.open_editor(at, cx);
                        }
                        Err(e) => {
                            this.notice = Some(Notice::Error(e.to_string()));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Edit::Rename(path, _) => {
                if basename(&path) == name {
                    cx.notify();
                    return;
                }
                self.rename_or_combine(path, name, cx);
            }
        }
    }

    /// Renames `path` to `name`; a folder given the name of a folder beside it is combined with
    /// that one instead, once asked: what it holds moves in (names taken there asked about), and
    /// it goes once empty.
    pub(super) fn rename_or_combine(&mut self, path: String, name: String, cx: &mut Context<Self>) {
        let into = join(&dirname(&path), &name);
        // Only the case changed (the computer's names don't tell "a" from "A", a ZIP's do): a
        // rename.
        let same_one = self.on_disk() && into.to_lowercase() == path.to_lowercase();
        let dev = self.dev.clone();
        let (p2, i2) = (path.clone(), into.clone());
        cx.spawn(async move |this, cx| {
            let both = cx
                .background_executor()
                .spawn(async move {
                    if same_one {
                        return None;
                    }
                    let a = dev.stat(&p2).ok().flatten()?;
                    let b = dev.stat(&i2).ok().flatten()?;
                    if !(a.dir && b.dir) {
                        return None;
                    }
                    let kids = dev.listdir(&p2).ok()?;
                    Some(kids.into_iter().map(|k| k.path).collect::<Vec<_>>())
                })
                .await;
            let _ = this.update(cx, |this, cx| match both {
                None => this.rename_now(path, name, cx),
                Some(kids) => {
                    let me = cx.entity().downgrade();
                    let old = basename(&path).to_string();
                    crate::ask::Ask::new(
                        format!("Combine “{old}” with “{name}”?"),
                        format!(
                            "A folder named “{name}” is already here. Everything in “{old}” \
                             moves into it, and “{old}” goes once it's empty. Files with the \
                             same name in both are asked about first."
                        ),
                        "Combine",
                        move |_, cx| {
                            let (from, into, kids) = (path.clone(), into.clone(), kids.clone());
                            let _ = me.update(cx, |_, cx| {
                                cx.emit(PaneEvent::Combine {
                                    from,
                                    into,
                                    paths: kids,
                                })
                            });
                        },
                    )
                    .icon(Icon::Folder)
                    .show(cx);
                }
            });
        })
        .detach();
    }

    /// Renames `path` to `name`.
    fn rename_now(&mut self, path: String, name: String, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        let renamed = join(&dirname(&path), &name);
        let src = self.src.clone();
        let (old, new) = (path.clone(), renamed.clone());
        // A video playing it lets go of it first, and plays on at its new name.
        let held = crate::player::let_go_of(&dev, &path, cx);
        let followed = dev.clone();
        self.work_either(
            format!("Renaming to {name}"),
            move || {
                let now = renamed_letting_go(&dev, &path, &name, held)?;
                let old = basename(&path).to_string();
                let what = format!("Renamed {old} to {name}");
                let u = Undo::Renames {
                    src,
                    items: vec![(now, old)],
                };
                Ok((None, Some((what, u))))
            },
            Some(renamed),
            move |this, worked, cx| {
                let to = if worked { &new } else { &old };
                crate::player::follow(&followed, &old, to, cx);
                if worked {
                    this.doc_moved(&old, &new, cx);
                }
            },
            cx,
        );
    }

    pub(super) fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let items = self.chosen_whole();
        if items.is_empty() {
            return;
        }
        if self.is_fixed(cx) {
            return;
        }
        self.ask_delete(items, cx)
    }

    fn ask_delete(&mut self, items: Vec<Entry>, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let places = [(self.dev.clone(), items[0].path.clone())];
        let again = items.clone();
        let go = move |cx: &mut App| {
            let _ = me.update(cx, |this, cx| this.ask_delete(again, cx));
        };
        if crate::ask::signed::first(&places, cx, go) {
            return;
        }
        let mac = self.on_disk();
        let (title, body) = match (items.as_slice(), mac) {
            (some, _) if let Some(zip) = one_zip(some) => {
                let zip = basename(&zip).to_string();
                (
                    match some {
                        [e] => format!("Delete “{}” from {zip}?", e.name),
                        _ => format!("Delete {} items from {zip}?", some.len()),
                    },
                    format!(
                        "{}{zip} is backed up on {} first, and {} puts it back as it was.",
                        if some.iter().any(|e| e.dir) {
                            "Folders go with everything in them. "
                        } else {
                            ""
                        },
                        platform::COMPUTER,
                        keys("⌘Z", "Ctrl+Z")
                    ),
                )
            }
            ([e], true) => (
                format!("Move “{}” to the {}?", e.name, trash_name()),
                format!(
                    "You can put it back from the {}, or with {}.",
                    trash_name(),
                    keys("⌘Z", "Ctrl+Z")
                ),
            ),
            (_, true) => (
                format!("Move {} items to the {}?", items.len(), trash_name()),
                format!(
                    "You can put them back from the {}, or with {}.",
                    trash_name(),
                    keys("⌘Z", "Ctrl+Z")
                ),
            ),
            ([e], false) => (
                format!("Delete “{}” from {}?", e.name, self.label),
                format!("A backup is kept on {}.", platform::COMPUTER),
            ),
            _ => (
                format!("Delete {} items from {}?", items.len(), self.label),
                format!(
                    "Files are backed up on {}; folders are deleted only when empty.",
                    platform::COMPUTER
                ),
            ),
        };
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            title,
            body,
            if mac { "Move to the Trash" } else { "Delete" },
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.delete_now(items.clone(), cx));
            },
        )
        .icon(Icon::Trash)
        .show(cx);
    }

    /// Deletes each item in turn, stopping at the first error: on the computer to the Trash (a file
    /// that can't go there is left, not deleted), elsewhere, as on a phone: files backed up first,
    /// folders only when empty (`Device::remove`).
    pub(super) fn delete_now(&mut self, items: Vec<Entry>, cx: &mut Context<Self>) {
        if let Some(zip) = one_zip(&items) {
            return self.delete_from_zip(zip, items, cx);
        }
        let (dev, mac, place) = (self.dev.clone(), self.on_disk(), self.label.clone());
        let src = self.src.clone();
        let n = items.len();
        let meter = Meter::new(n);
        let m = meter.clone();
        self.work_then(
            format!("Deleting {n} {}", if n == 1 { "item" } else { "items" }),
            move || {
                let paths: Vec<String> = items.iter().map(|e| e.path.clone()).collect();
                ferry_core::scripts::rules::before_delete(&dev, &paths)?;
                let mut trashed = 0;
                // What went to the Trash, for Undo to take back out.
                let mut binned: Vec<String> = vec![];
                // What was deleted with a backup can be put back (what went to the Trash comes
                // back from there).
                let mut gone: Vec<(String, bool, Option<String>)> = vec![];
                // The first that failed: what was done before it is still told and can be undone.
                let mut failed: Option<String> = None;
                for e in &items {
                    if m.stopped() {
                        break;
                    }
                    let done = if mac {
                        // The user was asked to move to the Trash, so nothing else is done to a
                        // file that can't go there: Delete permanently is a choice of its own.
                        match dev.trash(&e.path) {
                            Ok(true) => {
                                trashed += 1;
                                binned.push(e.path.clone());
                                Ok(())
                            }
                            Ok(false) => Err(format!(
                                "{} can't be moved to the {} (this disk has none). Use Delete permanently to remove it.",
                                e.name,
                                trash_name()
                            )),
                            Err(e) => Err(e.to_string()),
                        }
                    } else {
                        dev.remove(&e.path)
                            .map(|b| gone.push((e.path.clone(), e.dir, b)))
                            .map_err(|e| e.to_string())
                    };
                    if let Err(e) = done {
                        failed = Some(e);
                        break;
                    }
                    m.tick();
                }
                let done = trashed + gone.len();
                let stopped = failed.is_none() && done < n;
                if stopped && done == 0 {
                    return Ok((Some("Stopped: nothing was deleted.".into()), None));
                }
                if let Some(e) = &failed
                    && trashed == 0 && gone.is_empty() {
                        return Err(e.clone());
                    }
                let what = match items.as_slice() {
                    [e] => e.name.clone(),
                    _ => format!("{n} items"),
                };
                let backed = gone.iter().any(|g| g.2.is_some());
                let mut note = if let Some(e) = &failed {
                    format!("Stopped after {done} of {n}: {e}")
                } else if stopped {
                    format!("Stopped after {done} of {n}.")
                } else if trashed == n {
                    format!("Moved {what} to the {}.", trash_name())
                } else if backed {
                    format!(
                        "Deleted {what} from {place}. Backups are kept on {}.",
                        platform::COMPUTER
                    )
                } else {
                    format!("Deleted {what} from {place}.")
                };
                if (failed.is_some() || stopped) && trashed > 0 {
                    note.push_str(&format!(" {trashed} went to the {}.", trash_name()));
                }
                let undone = match items.as_slice() {
                    [e] => e.name.clone(),
                    _ => format!("{} items", gone.len()),
                };
                let undo = if !binned.is_empty() && src == "pc" {
                    let what = match binned.as_slice() {
                        [p] => basename(p).to_string(),
                        _ => format!("{} items", binned.len()),
                    };
                    Some((
                        format!("Moved {what} to the {}", trash_name()),
                        Undo::Trash { items: binned },
                    ))
                } else {
                    (!gone.is_empty()).then(|| {
                        (
                            format!("Deleted {undone} from {place}"),
                            Undo::Delete { src, items: gone },
                        )
                    })
                };
                Ok((Some(note), undo))
            },
            None,
            cx,
        );
        if n > 1 {
            self.counting(format!("Deleting {n} items"), meter, cx);
        }
    }

    /// Deletes files and folders of the ZIP `zip` in one go, folders with everything in them.
    fn delete_from_zip(&mut self, zip: String, items: Vec<Entry>, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        let (src, folder) = (self.src.clone(), self.path.clone());
        let what = match items.as_slice() {
            [e] => e.name.clone(),
            _ => format!("{} items", items.len()),
        };
        let doing = format!("Deleting {what} from {}", basename(&zip));
        let meter = Meter::percent();
        let m = meter.clone();
        self.work_then(
            doing.clone(),
            move || {
                let paths: Vec<String> = items.into_iter().map(|e| e.path).collect();
                ferry_core::scripts::rules::before_delete(&dev, &paths)?;
                let far = |f| m.far(f);
                let changed = match ferry_core::inside::remove_all(&dev, &paths, &m.stop, &far) {
                    Ok(changed) => changed,
                    Err(_) if m.stopped() => {
                        return Ok((Some("Stopped: nothing was deleted.".into()), None));
                    }
                    Err(e) => return Err(e.to_string()),
                };
                let did = format!("Deleted {what} from {}", basename(&zip));
                let undo = Undo::Archive(ferry_core::undo::Zipped {
                    src,
                    folder,
                    changed,
                });
                Ok((Some(format!("{did}.")), Some((did, undo))))
            },
            None,
            cx,
        );
        self.counting(doing, meter, cx);
    }

    pub(super) fn paths(&self) -> Vec<String> {
        self.chosen_whole().into_iter().map(|e| e.path).collect()
    }

    /// What Copy takes: the item picked in an archive's columns, else the items picked.
    fn clip_paths(&self) -> Vec<String> {
        match self.zip_picked() {
            Some(path) => vec![path],
            None => self.paths(),
        }
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.clip_paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::Clip {
                paths,
                moving: false,
            });
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.clip_paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::Clip {
                paths,
                moving: true,
            });
        }
    }

    pub(super) fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.no_folder_here(cx) {
            return;
        }
        cx.emit(PaneEvent::Paste { into: None });
    }

    /// Pastes into the one folder picked (its menu's Paste into).
    pub(super) fn paste_into(&mut self, _: &PasteInto, _: &mut Window, cx: &mut Context<Self>) {
        if let [e] = self.chosen().as_slice()
            && e.dir
        {
            cx.emit(PaneEvent::Paste {
                into: Some(e.path.clone()),
            });
        }
    }

    /// Makes the picture or text copied a file in the folder shown, its name ready to be typed
    /// over, or in the folder `into`.
    pub(crate) fn paste_new(&mut self, what: Pasted, into: Option<String>, cx: &mut Context<Self>) {
        if self.is_fixed(cx) {
            return;
        }
        let shown = into.is_none();
        let dir = into.unwrap_or_else(|| self.path.clone());
        let (dev, me, at) = (self.dev.clone(), cx.entity().downgrade(), dir.clone());
        let what = std::rc::Rc::new(std::cell::Cell::new(Some(what)));
        let w2 = what.clone();
        let go = move |cx: &mut App| {
            let _ = me.update(cx, |this, cx| {
                if let Some(what) = w2.take() {
                    this.paste_now(what, at, shown, cx);
                }
            });
        };
        if crate::ask::signed::first(&[(dev, join(&dir, "pasted"))], cx, go) {
            cx.notify();
            return;
        }
        if let Some(what) = what.take() {
            self.paste_now(what, dir, shown, cx);
        }
    }

    fn paste_now(&mut self, what: Pasted, dir: String, shown: bool, cx: &mut Context<Self>) {
        let (dev, src) = (self.dev.clone(), self.src.clone());
        let started = (src.clone(), self.path.clone());
        self.notice = Some(Notice::Working("Pasting".into()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let into = dir.clone();
            let job = async move { pasted::save(&dev, &into, what, chrono::Local::now()) };
            let done = cx.background_executor().spawn(job).await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(path) => {
                        let name = basename(&path).to_string();
                        let u = Undo::Copy {
                            to: src,
                            made: vec![path.clone()],
                        };
                        cx.emit(PaneEvent::Did(format!("Paste {name}"), u));
                        if !shown {
                            let to = Named::new(&this.src, &dir);
                            let words = format!("Made {name} in {}.", to.words);
                            this.tell_of(words, false, to, cx);
                        } else {
                            this.notice = None;
                            // Not when the pane has gone on to another folder meanwhile.
                            if (&this.src, &this.path) == (&started.0, &started.1) {
                                this.pick_none();
                                this.pending_select = Some(path);
                                this.pending_act = Some(FolderAct::Rename);
                            }
                        }
                    }
                    Err(e) => this.notice = Some(Notice::Error(e)),
                }
                this.changed_in((started.0, dir), cx);
            });
        })
        .detach();
    }

    pub(super) fn copy_to_other(
        &mut self,
        _: &CopyToOther,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.clip_paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::ToOther {
                paths,
                moving: false,
            });
        }
    }

    pub(super) fn send_nearby(&mut self, _: &SendNearby, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.clip_paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::SendNearby { paths });
        }
    }

    /// Whether the device shown downloads from web addresses itself.
    pub(super) fn takes_web(&self) -> bool {
        let dev = self.st.source(Some(&self.src));
        self.src != "pc" && dev.is_ok_and(|d| d.web_downloads())
    }

    pub(super) fn download_from_web(
        &mut self,
        _: &DownloadFromWeb,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.no_folder_here(cx) || self.is_fixed(cx) {
            return;
        }
        let why = if !self.takes_web() {
            "This is for another computer that Ferry reaches through its fsd with gRPC, once \
             “web_downloads = true” is under [api] in that fsd's config file."
        } else if ferry_core::inside::is_inside(&self.path) {
            "A download can't go into an archive: open a folder for it."
        } else {
            return cx.emit(PaneEvent::DownloadFromWeb);
        };
        self.tell(why.into(), true, cx);
    }

    pub(super) fn move_to_other(
        &mut self,
        _: &MoveToOther,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.clip_paths();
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
        if self.is_fixed(cx) {
            return;
        }
        if ferry_core::inside::is_inside(&self.path) {
            self.tell(
                "A ZIP's files can't be deleted permanently: Delete keeps a backup of the ZIP."
                    .into(),
                true,
                cx,
            );
            return;
        }
        if self.src != "pc" && !ferry_core::device::is_phone(self.dev.kind()) {
            self.tell(
                "A server's files can't be deleted permanently: Delete keeps a backup of them."
                    .into(),
                true,
                cx,
            );
            return;
        }
        let items = self.chosen_whole();
        if items.is_empty() {
            return;
        }
        let mac = self.on_disk();
        let title = match items.as_slice() {
            [e] => format!("Delete “{}” permanently?", e.name),
            _ => format!("Delete {} items permanently?", items.len()),
        };
        let folders = if items.iter().any(|e| e.dir) {
            "Folders go with everything in them. "
        } else {
            ""
        };
        let body = if mac {
            format!(
                "{folders}Nothing is put in the {} and no backup is kept: this can't be undone.",
                trash_name()
            )
        } else {
            format!(
                "{folders}No backup is kept on {}: this can't be undone.",
                platform::COMPUTER
            )
        };
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(title, body, "Delete permanently", move |_, cx| {
            let _ = me.update(cx, |this, cx| this.delete_forever_now(items.clone(), cx));
        })
        .icon(Icon::Trash)
        .danger()
        .show(cx);
    }

    pub(super) fn delete_forever_now(&mut self, items: Vec<Entry>, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        let n = items.len();
        let meter = Meter::new(n);
        let m = meter.clone();
        self.work(
            format!("Deleting {n} {}", if n == 1 { "item" } else { "items" }),
            move || {
                let paths: Vec<String> = items.iter().map(|e| e.path.clone()).collect();
                ferry_core::scripts::rules::before_delete(&dev, &paths)?;
                for e in &items {
                    if m.stopped() {
                        let done = m.done();
                        return Ok(Some(format!(
                            "Stopped after {done} of {n}: {done} deleted permanently."
                        )));
                    }
                    if let Err(err) = dev.remove_forever(&e.path) {
                        let done = m.done();
                        return Err(if done == 0 {
                            err.to_string()
                        } else {
                            format!("Stopped after {done} of {n}: {err}")
                        });
                    }
                    m.tick();
                }
                Ok(Some(match items.as_slice() {
                    [e] => format!("Deleted {} permanently.", e.name),
                    _ => format!("Deleted {n} items permanently."),
                }))
            },
            cx,
        );
        if n > 1 {
            self.counting(format!("Deleting {n} items permanently"), meter, cx);
        }
    }

    /// The one file picked, on the computer or copied to it from a device, for the system's
    /// apps to open; the work runs off the UI thread and says so when it fails.
    fn with_local_file(
        &mut self,
        what: &'static str,
        run: fn(&std::path::Path) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if let [e] = self.chosen().as_slice() {
            self.open_local(e.clone(), what, run, cx);
        }
    }

    /// File `e`, on the computer or copied to it from a device, for the system's apps to open.
    pub(super) fn open_local(
        &mut self,
        e: Entry,
        what: &'static str,
        run: fn(&std::path::Path) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if e.dir {
            return;
        }
        let (dev, mac) = (self.dev.clone(), self.on_disk());
        if !mac {
            self.notice = Some(Notice::Working(format!("Copying {} to open it", e.name)));
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let local = ferry_core::files::local_copy(&dev, mac, &e.path)?;
                    run(&local)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if matches!(this.notice, Some(Notice::Working(_))) {
                    this.notice = None;
                }
                if let Err(err) = done {
                    this.tell(format!("Couldn't {what}: {err}"), true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Quick Look on the Mac; elsewhere the file opens in its default app.
    pub(super) fn quick_look(&mut self, _: &QuickLook, _: &mut Window, cx: &mut Context<Self>) {
        self.with_local_file("show it", platform::quick_look, cx);
    }

    pub(super) fn open_in_app(&mut self, _: &OpenInApp, _: &mut Window, cx: &mut Context<Self>) {
        self.with_local_file("open it", platform::open, cx);
    }

    /// The names of the items picked, one to a line, on the system's clipboard.
    pub(super) fn copy_name(&mut self, _: &CopyName, _: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<String> = self.chosen().into_iter().map(|e| e.name).collect();
        if !names.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(names.join("\n")));
        }
    }

    /// The paths of the items picked (or of the folder shown), one to a line: the computer's
    /// own way of writing them ("C:\Users"), or a device's path on it.
    pub(super) fn copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        let mut paths = self.chosen_paths();
        if paths.is_empty() {
            paths.push(self.path.clone());
        }
        self.copy_paths(&paths, cx);
    }

    /// `paths` on the system's clipboard, one to a line, as `copy_path` writes them.
    pub(super) fn copy_paths(&self, paths: &[String], cx: &mut Context<Self>) {
        let whole: Vec<String> = paths.iter().map(|p| self.real_path(p)).collect();
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(whole.join("\n")));
    }

    /// The system's window about the item picked (or the folder shown): Get Info, Properties.
    /// Only for the computer's files.
    pub(super) fn get_info(&mut self, _: &GetInfo, _: &mut Window, cx: &mut Context<Self>) {
        if !self.on_disk() {
            return;
        }
        let path = match self.chosen().as_slice() {
            [e] => e.path.clone(),
            [] => self.path.clone(),
            _ => return,
        };
        self.show_info(path, cx);
    }

    /// The system's window about `path` on the computer, saying here when it can't open.
    pub fn show_info(&mut self, path: String, cx: &mut Context<Self>) {
        // Windows' Properties sheet must open on the UI thread: it's handed back here to run
        // while the work waits for it. Elsewhere nothing is handed back.
        let (tx, rx) = futures::channel::oneshot::channel::<Box<dyn FnOnce() + Send>>();
        let work = cx.background_executor().spawn(async move {
            platform::show_properties(
                move |f| {
                    tx.send(f)
                        .map_err(|_| "The window closed before it could open.".to_string())
                },
                &platform::native(&path),
            )
        });
        cx.spawn(async move |this, cx| {
            if let Ok(f) = rx.await {
                f();
            }
            if let Err(err) = work.await {
                let _ = this.update(cx, |this, cx| this.tell(err, true, cx));
            }
        })
        .detach();
    }

    /// Escape: nothing picked any more; then, with nothing left to clear, the preview closes too.
    pub(super) fn clear_selection(
        &mut self,
        _: &ClearSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu.take().is_some()
            | self.zip_menu.take().is_some()
            | self.col_menu.take().is_some()
            | self.tree_menu.take().is_some()
            | self.narrow_menu.take().is_some()
            | self.sub_list.take().is_some()
        {
            cx.notify();
            return;
        }
        if !self.selected.is_empty() {
            self.pick_none();
            self.show_preview(cx);
            cx.notify();
        } else if self.preview_on {
            self.toggle_preview(&TogglePreview, window, cx);
        } else {
            cx.propagate();
        }
    }

    /// Typing a name's first letters picks the next item whose name starts with them.
    pub(super) fn type_to_select(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        if m.control || m.alt || m.platform || m.function || !self.focus.is_focused(window) {
            return;
        }
        let Some(ch) = k.key_char.as_deref().filter(|c| {
            let mut it = c.chars();
            it.next().is_some_and(|c| !c.is_control()) && it.next().is_none()
        }) else {
            return;
        };
        let now = std::time::Instant::now();
        if self
            .typed_at
            .is_none_or(|at| now.duration_since(at).as_millis() > 1000)
        {
            self.typed.clear();
        }
        self.typed_at = Some(now);
        if ch == " " && self.typed.is_empty() {
            return;
        }
        self.typed.push_str(ch);
        let es = &self.entries;
        if let Some(i) = typed_match_by(es.len(), |i| es[i].name.as_str(), self.cursor, &self.typed)
        {
            self.select_only(i, cx);
            self.scroll_to(i, ScrollStrategy::Center);
        }
        cx.stop_propagation();
    }

    /// Adds the selected folder (or, with none, the folder shown) to the Favourites.
    pub(super) fn add_fav(&mut self, _: &AddFav, _: &mut Window, cx: &mut Context<Self>) {
        if self.src.is_empty() || ferry_core::inside::is_inside(&self.path) {
            return;
        }
        let path = match self.chosen().as_slice() {
            [e] if e.dir => e.path.clone(),
            _ => self.path.clone(),
        };
        cx.emit(PaneEvent::AddFav(self.src.clone(), path));
    }

    /// Shows the file picked in a pane of its own: text in the editor, another in the preview.
    pub(super) fn open_in_pane(&mut self, _: &OpenInPane, _: &mut Window, cx: &mut Context<Self>) {
        if let [e] = self.chosen().as_slice()
            && !e.dir
        {
            self.if_text(
                e.clone(),
                |_, e, cx| cx.emit(PaneEvent::OpenOne(Opening::Text(e.path))),
                |_, e, cx| cx.emit(PaneEvent::OpenOne(Opening::File(e.path))),
                cx,
            );
        }
    }

    /// Compares the two files picked in a pane of its own.
    pub(super) fn compare_pane(&mut self, _: &ComparePane, _: &mut Window, cx: &mut Context<Self>) {
        if let [a, b] = self.chosen().as_slice()
            && crate::preview::comparable(a, b)
        {
            let half = |e: &Entry| Half::File(e.path.clone());
            cx.emit(PaneEvent::OpenOne(Opening::Compare(half(a), half(b))));
        }
    }

    /// Opens the selected folder in a new tab.
    pub(super) fn open_in_tab(&mut self, _: &OpenInTab, _: &mut Window, cx: &mut Context<Self>) {
        if let [e] = self.chosen().as_slice()
            && e.dir
        {
            cx.emit(PaneEvent::OpenTab(e.path.clone()));
        }
    }
}

/// `path` on `dev` renamed `name`, giving its new path. When a player had it open (`held`), it
/// lets go on another thread, and Windows refuses to rename a file still open: tried again
/// for a moment.
fn renamed_letting_go(dev: &Device, path: &str, name: &str, held: bool) -> Result<String, String> {
    let mut tries = if held { 10 } else { 1 };
    loop {
        match dev.rename(path, name) {
            Ok(now) => return Ok(now),
            Err(e) => {
                tries -= 1;
                if tries == 0 {
                    return Err(e.to_string());
                }
                ferry_core::preview::media::ffmpeg::decode::let_go();
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
    }
}
