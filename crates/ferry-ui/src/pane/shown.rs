//! What a pane shows in place of its files (the editor, a book, a database) and beside or under them (the preview, the terminal).

use super::strip::ZipShown;
use super::*;

/// How `ask_remade` asks about a PDF made from another, and says what was done.
struct Remade {
    title: String,
    body: String,
    /// What the copy is, in its name: "a (smaller).pdf".
    what: &'static str,
    /// What's said of the copy, after its name.
    copied: String,
    /// What's said once it's in the original's place.
    replaced: String,
}

/// An archive's error, saying where its password is typed when that's what is wrong.
fn with_password_hint(why: String) -> String {
    if crate::ask::password::wanted(&why) {
        format!("{why} Open it in the preview to type its password, then try again.")
    } else {
        why
    }
}

impl Pane {
    /// Shows a database session opened elsewhere (a server's) in place of the files.
    pub fn open_db_session(
        &mut self,
        session: std::sync::Arc<dyn ferry_core::db::Session>,
        allow: bool,
        title: String,
        driver: String,
        sql_dir: String,
        cx: &mut Context<Self>,
    ) {
        let mac = self.st.pc.clone();
        let v = cx.new(|cx| {
            crate::db::DbView::from_session(mac, session, allow, title, driver, sql_dir, cx)
        });
        let sub = cx.subscribe(&v, |_, _, ev: &crate::db::DbEvent, cx| {
            if matches!(ev, crate::db::DbEvent::Close) {
                // The window closes the pane, or, the last one, has it show its files.
                cx.emit(PaneEvent::DbClosed);
            }
        });
        self.dbv = Some((v, sub));
        cx.notify();
    }

    /// Opens the book at `path` (on this pane's device) to read or edit, in place of the files.
    pub fn open_book(&mut self, path: String, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        let v = cx.new(|cx| crate::books::BookView::new(dev, path, cx));
        let sub = cx.subscribe(&v, |this, _, ev: &crate::books::BookEvent, cx| match ev {
            crate::books::BookEvent::Close => {
                // The preview goes on from where the book was read.
                if let Some((v, _)) = &this.book {
                    let v = v.read(cx);
                    if let Some(p) = v.place(cx) {
                        crate::books::place::keep(v.path(), p);
                    }
                }
                this.book = None;
                this.focus_next = true;
                cx.notify();
            }
            crate::books::BookEvent::Saved => this.load(cx),
            crate::books::BookEvent::Prefs => cx.emit(PaneEvent::Moved),
        });
        self.book = Some((v, sub));
        cx.notify();
    }

    /// Edits `path`, a file of the computer's, in the pane, showing its folder.
    pub fn edit_file(&mut self, path: String, cx: &mut Context<Self>) {
        let dir = dirname(&path);
        if self.src != "pc" || self.path != dir {
            self.open_place("pc", dir, cx);
        }
        self.open_editor(path, cx);
    }

    /// As `edit_file`, in the Editor's preview tab: in place of the file previewed there, unless
    /// that was changed.
    pub fn preview_file(&mut self, path: String, cx: &mut Context<Self>) {
        let dir = dirname(&path);
        if self.src != "pc" || self.path != dir {
            self.open_place("pc", dir, cx);
        }
        self.preview_text(path, cx);
    }

    /// Opens `path`, in the folder `root` or one under it, in the Editor's preview tab, with the
    /// bytes `cols` of line `line` (from 0) selected. The folder shown stays if the file is in it.
    pub fn open_line(
        &mut self,
        root: &str,
        path: String,
        line: usize,
        cols: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let under = |dir: &str| {
            path.strip_prefix(dir.trim_end_matches('/'))
                .is_some_and(|rest| rest.starts_with('/'))
        };
        if self.src != "pc" || !under(&self.path) {
            self.open_place("pc", root.to_string(), cx);
        }
        self.go_to = Some((path.clone(), line, cols));
        self.preview_text(path, cx);
    }

    /// Selects what `open_line` asked for, once its file is the one shown.
    fn select_found(&mut self, cx: &mut Context<Self>) {
        let Some(Doc::Text { ed, .. }) = self.docs.get(self.doc_at) else {
            return;
        };
        if self
            .go_to
            .as_ref()
            .is_some_and(|g| g.0 == ed.read(cx).path())
        {
            let text = ed.read(cx).text.clone();
            if let Some((_, line, cols)) = self.go_to.take() {
                text.update(cx, |e, cx| e.select_at(line, cols, cx));
            }
        }
    }

    /// Edits the selected file as text, in the pane.
    /// ⌃`: shows the terminal (a shell on the pane's device, in its folder) or hides it.
    pub(super) fn toggle_terminal(
        &mut self,
        _: &ToggleTerminal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.term_on {
            self.term_on = false;
            self.focus(window, cx);
            cx.notify();
            return;
        }
        // On another device than the one shown now: a new shell, on this one.
        if self.term.as_ref().is_some_and(|t| t.1 != self.src) {
            self.term = None;
        }
        if self.term.is_none() {
            let (dev, path, label) = (self.dev.clone(), self.path.clone(), self.label.clone());
            let on_computer = self.on_disk();
            let v = cx.new(|cx| TermView::new(dev, path, label, on_computer, cx));
            let sub = cx.subscribe_in(&v, window, |this, _, ev: &TermEvent, window, cx| match ev {
                TermEvent::Hide => {
                    this.term_on = false;
                    this.focus(window, cx);
                    cx.notify();
                }
                TermEvent::New => {
                    let path = this.path.clone();
                    if let Some((t, _, _)) = &this.term {
                        t.update(cx, |t, cx| t.new_shell(&path, cx));
                    }
                }
                TermEvent::CdHere => {
                    let path = this.path.clone();
                    if let Some((t, _, _)) = &this.term {
                        t.update(cx, |t, cx| t.cd(&path, cx));
                    }
                }
            });
            self.term = Some((v, self.src.clone(), sub));
        }
        self.term_on = true;
        if let Some((t, _, _)) = &self.term {
            t.update(cx, |x, cx| x.focus(window, cx));
        }
        cx.notify();
    }

    /// The EPUB picked, opened in the book view: to read and edit, or checked first.
    fn picked_book(&self) -> Option<String> {
        match self.chosen().as_slice() {
            [e] if !e.dir && is_epub(&e.name) => Some(e.path.clone()),
            _ => None,
        }
    }

    pub(super) fn read_book(&mut self, _: &ReadBook, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.picked_book() {
            self.open_book(p, cx);
        }
    }

    pub(super) fn check_book(&mut self, _: &CheckBook, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.picked_book() {
            self.open_book(p, cx);
            if let Some((b, _)) = &self.book {
                b.update(cx, |b, _| b.check_first());
            }
        }
    }

    /// Show as text / as bytes: the preview shows the file picked that way, shown if it was
    /// hidden.
    fn show_picked_as(&mut self, bytes: bool, cx: &mut Context<Self>) {
        let how = if bytes {
            crate::preview::As::Bytes
        } else {
            crate::preview::As::Text
        };
        self.preview_as(Some(how), cx);
    }

    #[cfg(test)]
    pub fn preview(&self) -> &gpui::Entity<crate::preview::Preview> {
        &self.preview
    }

    /// Shows the computer's document `path` selected in its folder and in the preview, at what
    /// Find in folder found.
    pub fn show_document(
        &mut self,
        path: String,
        look: crate::find_in::Look,
        cx: &mut Context<Self>,
    ) {
        // The Editor has no room for the files' preview.
        if self.view == View::Code {
            self.set_view(View::List, cx);
        }
        if !self.preview_on {
            self.preview_on = true;
            cx.emit(PaneEvent::Moved);
        }
        self.preview
            .update(cx, |p, cx| p.look_for(path.clone(), look, cx));
        self.show_file("pc", path, cx);
    }

    /// The one file picked, shown in the preview as `how` (`None`: as usual); the preview is
    /// turned on for it.
    pub(super) fn preview_as(&mut self, how: Option<crate::preview::As>, cx: &mut Context<Self>) {
        if !matches!(self.chosen().as_slice(), [e] if !e.dir) {
            return;
        }
        if !self.preview_on {
            self.preview_on = true;
            cx.emit(PaneEvent::Moved);
            self.show_preview(cx);
        }
        self.preview.update(cx, |p, cx| p.show_forced(how, cx));
        cx.notify();
    }

    pub(super) fn show_as_text(&mut self, _: &ShowAsText, _: &mut Window, cx: &mut Context<Self>) {
        self.show_picked_as(false, cx);
    }

    pub(super) fn show_as_bytes(
        &mut self,
        _: &ShowAsBytes,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_picked_as(true, cx);
    }

    /// Open as ZIP in columns: the picked file's insides as more columns, as a ZIP's are.
    pub(super) fn open_as_zip(&mut self, _: &OpenAsZip, _: &mut Window, cx: &mut Context<Self>) {
        if let [e] = self.chosen().as_slice()
            && !e.dir
        {
            self.as_zip.insert(e.path.clone());
            self.show_preview(cx);
            cx.notify();
        }
    }

    /// Convert to ZIP: the RAR, 7z or tar picked made a ZIP beside it (`x.zip`, or `x (2).zip`
    /// when that's taken), off the UI thread.
    pub(super) fn convert_to_zip(
        &mut self,
        _: &ConvertToZip,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = match self.chosen().as_slice() {
            [e] if !e.dir && ferry_core::preview::archive::packed::is_packed(&e.name) => e.clone(),
            _ => return,
        };
        let dev = self.dev.clone();
        let doing = format!("Converting {} to a ZIP", e.name);
        let meter = Meter::percent();
        let m = meter.clone();
        self.work(
            doing.clone(),
            move || {
                let got = ferry_core::preview::archive::packed::to_zip(
                    &dev,
                    &e.path,
                    e.size,
                    &m.stop,
                    &|far| m.far(far),
                );
                if m.stopped() && got.is_err() {
                    return Ok(Some(format!("Stopped: no ZIP was made from {}.", e.name)));
                }
                let (made, n) = got.map_err(|why| {
                        // The password is typed where the archive is opened, then kept.
                        if crate::ask::password::wanted(&why) {
                            format!("{why} Open it in the preview to type its password, then convert it again.")
                        } else {
                            why
                        }
                    })?;
                let files = if n == 1 { "file" } else { "files" };
                Ok(Some(format!(
                    "Made {} from {}: {n} {files}.",
                    ferry_core::device::basename(&made),
                    e.name
                )))
            },
            cx,
        );
        self.counting(doing, meter, cx);
    }

    /// The folder Add from an archive… adds to: the one ZIP picked, or with nothing picked the
    /// folder of a ZIP shown.
    pub(super) fn zip_to_add_to(&self) -> Option<String> {
        use ferry_core::inside;
        if self.dev.only_read() {
            return None;
        }
        let at = match self.chosen().as_slice() {
            [e] if !e.dir && inside::is_archive(&e.name) => inside::folder_of(&e.path),
            [] if !self.is_search() => self.path.clone(),
            _ => return None,
        };
        inside::can_change(&at).then_some(at)
    }

    /// Add from an archive…: asks for an archive on the computer, then which of its files, and
    /// adds them to the ZIP.
    pub(super) fn merge_archive(
        &mut self,
        _: &MergeArchive,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.zip_to_add_to() else {
            self.tell("Pick a ZIP to add files to, or open one.".into(), true, cx);
            return;
        };
        let o = gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose what to add".into()),
        };
        let picked = crate::browse::paths_of(cx, o, crate::browse::ARCHIVES);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(got))) = picked.await else {
                return;
            };
            let Some(from) = got.first().map(|p| platform::app_path(p)) else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.merge_from(folder, from, cx));
        })
        .detach();
    }

    /// Asks which files of the computer's archive `from` go into `folder` of a ZIP, then adds
    /// them.
    pub(super) fn merge_from(&mut self, folder: String, from: String, cx: &mut Context<Self>) {
        use ferry_core::inside;
        let (dev, pc) = (self.dev.clone(), self.st.pc.clone());
        let (me, places) = (cx.entity().downgrade(), [(dev.clone(), folder.clone())]);
        let (folder2, from2) = (folder.clone(), from.clone());
        let go = move |cx: &mut App| {
            let _ = me.update(cx, |this, cx| this.merge_from(folder2, from2, cx));
        };
        if crate::ask::signed::first(&places, cx, go) {
            return;
        }
        let src = self.src.clone();
        self.notice = Some(Notice::Working(format!("Reading {}", basename(&from))));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (d, p, f, a) = (dev.clone(), pc.clone(), folder.clone(), from.clone());
            let picks = cx
                .background_executor()
                .spawn(async move { inside::picks(&d, &f, &p, &a).map_err(|e| e.to_string()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let picks = match picks {
                    Ok(picks) => picks,
                    Err(why) => {
                        this.notice = Some(Notice::Error(with_password_hint(why)));
                        return cx.notify();
                    }
                };
                this.notice = None;
                cx.notify();
                let zip = inside::split(&folder).map_or("", |x| basename(x.0));
                let me = cx.entity().downgrade();
                let (from_name, zip) = (basename(&from).to_string(), zip.to_string());
                let (to, other) = (zip.clone(), from_name.clone());
                let done = move |chosen: Vec<String>, _: usize, _: &mut Window, cx: &mut App| {
                    let (dev, pc) = (dev.clone(), pc.clone());
                    let (folder, from, src) = (folder.clone(), from.clone(), src.clone());
                    let (from_name, zip) = (from_name.clone(), to.clone());
                    let _ = me.update(cx, |this, cx| {
                        let doing = format!("Adding to {zip} from {from_name}");
                        let meter = Meter::percent();
                        let m = meter.clone();
                        this.work_then(
                            doing.clone(),
                            move || {
                                let far = |f| m.far(f);
                                let got = inside::merge(
                                    &dev, &folder, &pc, &from, &chosen, &m.stop, &far,
                                );
                                let changed = match got {
                                    Ok(changed) => changed,
                                    Err(_) if m.stopped() => {
                                        let said = format!("Stopped: {zip} is as it was.");
                                        return Ok((Some(said), None));
                                    }
                                    Err(e) => return Err(with_password_hint(e.to_string())),
                                };
                                let n = changed.files;
                                let files = if n == 1 { "file" } else { "files" };
                                let did = format!("Added {n} {files} to {zip} from {from_name}");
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
                        this.counting(doing, meter, cx);
                    });
                };
                crate::ask::merge::ask(&other, &zip, picks, done, cx);
            });
        })
        .detach();
    }

    /// Convert to Ferry index: the file list picked made an index beside it (`x.fsid`, or
    /// `x (2).fsid` when that's taken), off the UI thread.
    pub(super) fn convert_to_fsid(
        &mut self,
        _: &ConvertToFsid,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = match self.chosen().as_slice() {
            [e] if !e.dir && crate::db::is_list(&e.name) => e.clone(),
            _ => return,
        };
        let dev = self.dev.clone();
        let doing = format!("Converting {} to an index", e.name);
        let meter = Meter::percent();
        let m = meter.clone();
        self.work(
            doing.clone(),
            move || {
                let far = |f| m.far(f);
                let got = crate::db::fsid::to_fsid(&dev, &e.path, e.size, &m.stop, &far);
                if m.stopped() && got.is_err() {
                    return Ok(Some(format!("Stopped: no index was made from {}.", e.name)));
                }
                let made = got?;
                let count = |n: u64, what: &str| {
                    let s = if n == 1 { "" } else { "s" };
                    format!("{} {what}{s}", crate::pane::grouped(n))
                };
                let mut said = format!(
                    "Made {} from {}: {}.",
                    ferry_core::device::basename(&made.path),
                    e.name,
                    count(made.entries, "item")
                );
                if made.skipped > 0 {
                    let left_out = count(made.skipped, "line");
                    said.push_str(&format!(" {left_out} couldn't be read."));
                }
                Ok(Some(said))
            },
            cx,
        );
        self.counting(doing, meter, cx);
    }

    /// The PDFs picked, when nothing else is.
    pub(super) fn chosen_pdfs(&self) -> Vec<Entry> {
        let picked = self.chosen();
        match picked
            .iter()
            .all(|e| !e.dir && crate::preview::is_pdf(&e.name))
        {
            true => picked,
            false => vec![],
        }
    }

    /// Reduce file size: makes the PDF picked smaller off the UI thread, its pages looking the
    /// same, then says what that saves and asks where it goes.
    pub(super) fn reduce_pdf(&mut self, _: &ReducePdf, _: &mut Window, cx: &mut Context<Self>) {
        use ferry_core::preview::pdf::shrink;
        let e = match self.chosen_pdfs().as_slice() {
            [e] => e.clone(),
            _ => return,
        };
        let (dev, src) = (self.dev.clone(), self.src.clone());
        let doing = format!("Making {} smaller", e.name);
        let meter = Meter::percent();
        let m = meter.clone();
        let made = Arc::new(std::sync::Mutex::new(None));
        let (put, from, file) = (made.clone(), dev.clone(), e.clone());
        self.work_run(
            doing.clone(),
            move || {
                let far = |f| m.far(f);
                let watch = ferry_core::preview::pdf::write::Watch {
                    stop: &m.stop,
                    far: &far,
                };
                let got = shrink::make(&from, &file.path, watch);
                if m.stopped() && got.is_err() {
                    return Ok((Some(format!("Stopped: {} is as it was.", file.name)), None));
                }
                let small = got?;
                if !small.worth_it() {
                    let said = format!(
                        "{} can't be made smaller without changing how its pages look.",
                        file.name
                    );
                    return Ok((Some(said), None));
                }
                *put.lock().unwrap_or_else(|p| p.into_inner()) = Some(small);
                Ok((None, None))
            },
            None,
            move |this, _, cx| {
                let small = made.lock().unwrap_or_else(|p| p.into_inner()).take();
                if let Some(small) = small {
                    this.ask_reduced(src, dev, e, small, cx);
                }
            },
            false,
            cx,
        );
        self.counting(doing, meter, cx);
    }

    /// Asks whether the smaller PDF goes beside the one at `e` or in its place.
    fn ask_reduced(
        &mut self,
        src: String,
        dev: Arc<Device>,
        e: Entry,
        small: ferry_core::preview::pdf::shrink::Smaller,
        cx: &mut Context<Self>,
    ) {
        let (was, now) = (small.was, small.now);
        let saved = 100 - (now * 100).div_ceil(was.max(1)).min(100);
        let [was, now] = [was, now].map(crate::folder::human_size);
        let asked = Remade {
            title: format!("Make {} smaller?", e.name),
            body: format!(
                "{} becomes {}, {saved}% smaller. Its pages look the same. If you replace it, the original is kept as a backup.",
                was, now
            ),
            what: "smaller",
            copied: format!("{now} instead of {was}"),
            replaced: format!("{} is {now} now, from {was}.", e.name),
        };
        self.ask_remade((src, dev, e), small.made, asked, cx);
    }

    /// Remove password: makes the PDF picked without it off the UI thread, then asks where that
    /// goes.
    pub(super) fn unlock_pdf(&mut self, _: &UnlockPdf, _: &mut Window, cx: &mut Context<Self>) {
        if let [e] = self.chosen_pdfs().as_slice() {
            self.unlock((self.src.clone(), self.dev.clone(), e.clone()), cx);
        }
    }

    /// Remove password for this PDF, asking for its password when it isn't known yet.
    fn unlock(&mut self, pdf: (String, Arc<Device>, Entry), cx: &mut Context<Self>) {
        use ferry_core::preview::pdf::unlock;
        let doing = format!("Removing the password from {}", pdf.2.name);
        let meter = Meter::percent();
        let m = meter.clone();
        let made = Arc::new(std::sync::Mutex::new(None));
        let (put, from, file) = (made.clone(), pdf.1.clone(), pdf.2.clone());
        self.work_run(
            doing.clone(),
            move || {
                let far = |f| m.far(f);
                let watch = ferry_core::preview::pdf::write::Watch {
                    stop: &m.stop,
                    far: &far,
                };
                let got = unlock::make(&from, &file.path, watch);
                if m.stopped() && got.is_err() {
                    return Ok((Some(format!("Stopped: {} is as it was.", file.name)), None));
                }
                // Asked for in a dialog, not said as something that went wrong.
                let asks = matches!(&got, Err(why) if crate::ask::password::wanted(why));
                if got.is_err() && !asks {
                    return got.map(|_| (None, None));
                }
                *put.lock().unwrap_or_else(|p| p.into_inner()) = Some(got);
                Ok((None, None))
            },
            None,
            move |this, _, cx| match made.lock().unwrap_or_else(|p| p.into_inner()).take() {
                Some(Ok(got)) => this.ask_unlocked(pdf, got, cx),
                Some(Err(why)) => {
                    let me = cx.entity().downgrade();
                    let (dev, path) = (pdf.1.clone(), pdf.2.path.clone());
                    let again = move |_: &mut Window, cx: &mut App| {
                        let _ = me.update(cx, |this, cx| this.unlock(pdf.clone(), cx));
                    };
                    crate::ask::password::ask_for(dev, &path, &why, again, cx);
                }
                None => {}
            },
            false,
            cx,
        );
        self.counting(doing, meter, cx);
    }

    /// Asks whether the PDF without its password goes beside the one with it or in its place.
    fn ask_unlocked(
        &mut self,
        pdf: (String, Arc<Device>, Entry),
        got: ferry_core::preview::pdf::unlock::Unlocked,
        cx: &mut Context<Self>,
    ) {
        let name = &pdf.2.name;
        let signed = match got.signed {
            true => " Its digital signature won't be valid without the password.",
            false => "",
        };
        let asked = Remade {
            title: format!("Remove the password from {name}?"),
            body: format!(
                "Anyone who gets the file will be able to read, print and change it.{signed} If you replace it, the original is kept as a backup, still with its password."
            ),
            what: "unlocked",
            copied: "it has no password".into(),
            replaced: format!("{name} has no password now."),
        };
        self.ask_remade(pdf, got.made, asked, cx);
    }

    /// Asks whether a PDF made from the one at `pdf` goes beside it or in its place.
    fn ask_remade(
        &mut self,
        (src, dev, e): (String, Arc<Device>, Entry),
        made: ferry_core::preview::pdf::write::Made,
        asked: Remade,
        cx: &mut Context<Self>,
    ) {
        let Remade {
            title,
            body,
            what,
            copied,
            replaced,
        } = asked;
        let made = Arc::new(made);
        let (copy, copy_dev, copy_of) = (made.clone(), dev.clone(), e.clone());
        let (me, me_too) = (cx.entity().downgrade(), cx.entity().downgrade());
        crate::ask::Ask::new(title, body, "Save a copy", move |_, cx| {
            let (made, dev, e) = (copy.clone(), copy_dev.clone(), copy_of.clone());
            let copied = copied.clone();
            let _ = me.update(cx, |this, cx| {
                this.work(
                    format!("Saving a copy of {}", e.name),
                    move || {
                        let to = made.save_beside(&dev, &e.path, what)?;
                        let name = ferry_core::device::basename(&to);
                        Ok(Some(format!("Made {name}: {copied}.")))
                    },
                    cx,
                )
            });
        })
        .or("Replace it", move |_, cx| {
            let (made, dev, e) = (made.clone(), dev.clone(), e.clone());
            let replaced = replaced.clone();
            let _ = me_too.update(cx, |this, cx| {
                if this.preview.read(cx).unsaved_at(&src, &e.path, cx) {
                    this.notice = Some(Notice::Error(format!(
                        "{} has changes that aren't saved: save or discard them first.",
                        e.name
                    )));
                    return cx.notify();
                }
                this.work(
                    format!("Replacing {}", e.name),
                    move || {
                        made.replace(&dev, &e.path)?;
                        Ok(Some(replaced))
                    },
                    cx,
                )
            });
        })
        .icon(Icon::FilePlus)
        .show(cx);
    }

    /// Merge PDFs: the PDFs picked made one beside them, in the order they're listed, off the UI
    /// thread.
    pub(super) fn merge_pdfs(&mut self, _: &MergePdfs, _: &mut Window, cx: &mut Context<Self>) {
        let paths: Vec<String> = self.chosen_pdfs().into_iter().map(|e| e.path).collect();
        if paths.len() < 2 {
            return;
        }
        let dev = self.dev.clone();
        let doing = format!("Merging {} PDFs", paths.len());
        let meter = Meter::percent();
        let m = meter.clone();
        self.work(
            doing.clone(),
            move || {
                let far = |f| m.far(f);
                let watch = ferry_core::preview::pdf::write::Watch {
                    stop: &m.stop,
                    far: &far,
                };
                let got = ferry_core::preview::pdf::pages::merge(&dev, &paths, watch);
                if m.stopped() && got.is_err() {
                    return Ok(Some("Stopped: no PDF was made.".into()));
                }
                Ok(Some(format!(
                    "Made {} from {} PDFs, in the order they're listed.",
                    ferry_core::device::basename(&got?),
                    paths.len()
                )))
            },
            cx,
        );
        self.counting(doing, meter, cx);
    }

    /// Whether Archive is offered: for one folder, or several items of a folder. Not for
    /// several a search found, which can be from anywhere, nor in an archive.
    pub(super) fn can_archive(&self) -> bool {
        let picked = self.chosen_whole();
        let fits = match picked.as_slice() {
            [] => false,
            [e] => e.dir,
            _ => !self.is_search() && self.found.is_none(),
        };
        fits && !picked
            .iter()
            .any(|e| ferry_core::inside::is_inside(&e.path))
    }

    /// Archive: asks for the archive's name, offering a ZIP named as the folder the items are in
    /// (or the picked folder's own, when it's one), then packs them (`archive_into`): a tar when
    /// the name typed ends in a tar's extension (`pack::Kind::of`).
    pub(super) fn archive_as_zip(
        &mut self,
        _: &ArchiveAsZip,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use ferry_core::files::pack;
        if !self.can_archive() {
            return;
        }
        let picked = self.chosen_whole();
        let what = match picked.as_slice() {
            [e] => e.name.clone(),
            many => format!("{} items", many.len()),
        };
        let paths: Vec<String> = picked.into_iter().map(|e| e.path).collect();
        let dir = pack::zip_place(&paths, |_| false).0;
        // Only this folder's names are known here; `to_zip` looks in any.
        let there: std::collections::HashSet<String> = self
            .all
            .iter()
            .filter(|e| ferry_core::device::dirname(&e.path) == dir)
            .map(|e| e.name.to_lowercase())
            .collect();
        let (_, name) = pack::zip_place(&paths, |n| there.contains(&n.to_lowercase()));
        let place = match ferry_core::device::basename(&dir) {
            "" => dir.clone(),
            name => name.to_string(),
        };
        let pane = cx.entity().downgrade();
        crate::ask::name::ask_for(
            (
                format!("Archive {what}"),
                format!(
                    "The archive goes in {place}. What's packed stays where it is. End the name \
                     in .tar, .tar.gz, .tar.bz2 or .tar.zst for a tar instead of a ZIP."
                ),
                "Archive",
            ),
            name,
            move |typed| {
                let name = pack::archive_called(typed)?;
                if there.contains(&name.to_lowercase()) {
                    return Err(format!("{name} is already there. Type another name."));
                }
                Ok(name)
            },
            move |name, _, cx| {
                let (paths, what) = (paths.clone(), what.clone());
                let _ = pane.update(cx, |p, cx| p.archive_into(name, paths, what, cx));
            },
            cx,
        );
    }

    /// Packs `paths` (`what`, in words) into the archive `name` beside them, off the UI thread.
    fn archive_into(
        &mut self,
        name: String,
        paths: Vec<String>,
        what: String,
        cx: &mut Context<Self>,
    ) {
        let dev = self.dev.clone();
        let kind = ferry_core::files::pack::Kind::of(&name).label();
        let doing = format!("Archiving {what} as a {kind}");
        let meter = Meter::percent();
        let m = meter.clone();
        self.work(
            doing.clone(),
            move || {
                let got = ferry_core::files::pack::archive(&dev, &paths, &name, &m.stop, &|far| {
                    m.far(far)
                });
                if m.stopped() && got.is_err() {
                    return Ok(Some(format!("Stopped: no {kind} was made from {what}.")));
                }
                let (made, n) = got?;
                let files = if n == 1 { "file" } else { "files" };
                Ok(Some(format!(
                    "Made {} from {what}: {n} {files}.",
                    ferry_core::device::basename(&made)
                )))
            },
            cx,
        );
        self.counting(doing, meter, cx);
    }

    pub(super) fn edit_text(&mut self, _: &EditText, _: &mut Window, cx: &mut Context<Self>) {
        if let [e] = self.chosen().as_slice()
            && !e.dir
        {
            let path = e.path.clone();
            self.open_editor(path, cx);
        }
    }

    /// Reads `path` (in the background) and edits it in the pane, in a tab of the Editor view;
    /// shows its tab when it's open already.
    pub(super) fn open_editor(&mut self, path: String, cx: &mut Context<Self>) {
        self.open_text(path, true, cx)
    }

    /// Opens `path` as [`open_editor`](Self::open_editor) does, in the preview tab: in place of
    /// the file there, unless that was changed. Opened again with `keep`, it stays open.
    pub(super) fn preview_text(&mut self, path: String, cx: &mut Context<Self>) {
        self.open_text(path, false, cx)
    }

    fn open_text(&mut self, path: String, keep: bool, cx: &mut Context<Self>) {
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| matches!(d, Doc::Text { ed: e, .. } if e.read(cx).path() == path))
        {
            if keep {
                self.keep_doc(i, cx);
            }
            self.show_editor(cx);
            self.show_doc(i, cx);
            self.select_found(cx);
            return;
        }
        let dev = self.dev.clone();
        let name = basename(&path).to_string();
        self.notice = Some(Notice::Working(format!("Opening {name}")));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let d = dev.clone();
            let p = path.clone();
            let read = cx
                .background_executor()
                .spawn(async move { FileEditor::read(&d, &p) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((text, version)) => {
                        this.notice = None;
                        // Opened twice before the first read was done: its tab is shown.
                        if let Some(i) = this.docs.iter().position(
                            |d| matches!(d, Doc::Text { ed: e, .. } if e.read(cx).path() == path),
                        ) {
                            if keep {
                                this.keep_doc(i, cx);
                            }
                            this.show_editor(cx);
                            this.show_doc(i, cx);
                            this.select_found(cx);
                            cx.notify();
                            return;
                        }
                        let ed = cx.new(|cx| {
                            let ed = FileEditor::new(dev, path, text, version, cx);
                            // Its status bar goes across the pane, under the tree too (`code_status`).
                            ed.text.update(cx, |e, _| e.bar_outside = true);
                            ed
                        });
                        let sub = cx.subscribe(&ed, |this, ed, ev: &FileEvent, cx| match ev {
                            FileEvent::Closed => this.drop_doc(&ed, cx),
                            FileEvent::Saved => {
                                this.timeline.stale();
                                this.changed(cx)
                            }
                        });
                        // A file opened from the list starts the tree at its folder again; one
                        // opened in the Editor leaves its folders as they are.
                        if this.view != View::Code && this.docs.is_empty() && this.peek.is_none() {
                            this.code_open.clear();
                            this.code_rows = None;
                        }
                        let doc = Doc::Text {
                            ed: ed.clone(),
                            _sub: sub,
                        };
                        if keep {
                            this.docs.push(doc);
                            this.doc_at = this.docs.len() - 1;
                        } else {
                            // In the preview tab's place, as the only file previewed.
                            let at = this.take_loose(cx).unwrap_or(this.docs.len());
                            this.docs.insert(at, doc);
                            this.doc_at = at;
                            this.loose = Some(ed);
                            this.peek = None;
                        }
                        this.peek_on = false;
                        this.show_editor(cx);
                        this.select_found(cx);
                        this.focus_next = true;
                    }
                    Err(e) => {
                        this.go_to = None;
                        this.notice = Some(Notice::Error(e))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn show_preview(&mut self, cx: &mut Context<Self>) {
        // In columns, a ZIP picked gets its columns, and a file picked in them is what's shown.
        let from_zip = self.follow_zip(cx).then(|| self.zip_shown()).flatten();
        // And a folder picked gets a column listing it.
        self.follow_folder(cx);
        if !self.preview_on {
            return;
        }
        let (src, mac) = (self.src.clone(), self.st.pc.clone());
        self.preview.update(cx, |p, _| p.media_from(src, mac));
        if let Some(z) = from_zip {
            let mac = self.st.pc.clone();
            let (key, dev) = (self.cache_key(), self.dev.clone());
            self.preview.update(cx, |p, cx| match z {
                ZipShown::Copy(e, context) => {
                    p.show("pc".into(), mac, Some(e), cx);
                    p.set_context(Some(context), cx);
                }
                ZipShown::InPlace(f) => {
                    p.show_zip_file(key, dev, f, cx);
                }
                ZipShown::Note(name, words, context) => {
                    p.say(name, words, cx);
                    p.set_context(Some(context), cx);
                }
            });
            return;
        }
        if self.selected.len() > 1 {
            let picked = self.chosen();
            let bytes = picked.iter().filter(|e| !e.dir).map(|e| e.size).sum();
            let n = picked.len();
            // Two to four pictures can be compared side by side, and two text files line by line.
            let pictures = (2..=4).contains(&n)
                && picked
                    .iter()
                    .all(|e| !e.dir && crate::preview::is_picture(&e.name));
            let texts = n == 2 && crate::preview::comparable(&picked[0], &picked[1]);
            let compare =
                (pictures || texts).then(|| (self.cache_key(), self.dev.clone(), picked.clone()));
            self.preview
                .update(cx, |p, cx| p.several(n, bytes, compare, cx));
            return;
        }
        let one = (self.selected.len() == 1)
            .then(|| self.chosen().into_iter().next())
            .flatten();
        let (key, dev) = (self.cache_key(), self.dev.clone());
        if let Some(e) = one.as_ref().filter(|e| !e.dir) {
            crate::rules::opened(dev.clone(), e.path.clone(), cx);
        }
        self.preview.update(cx, |p, cx| p.show(key, dev, one, cx));
        // The pictures before and after are read ahead.
        let pics: Vec<bool> = self
            .entries
            .iter()
            .map(|e| !e.dir && crate::preview::is_picture(&e.name))
            .collect();
        let near: Vec<_> = [1, -1]
            .into_iter()
            .filter_map(|by| super::helpers::next_picture(&pics, self.cursor, by))
            .filter_map(|i| self.entries.get(i).cloned())
            .collect();
        let place = self
            .cursor
            .filter(|c| pics.get(*c) == Some(&true))
            .map(|c| {
                let before = pics[..c].iter().filter(|p| **p).count();
                (before + 1, pics.iter().filter(|p| **p).count())
            });
        // Full screen, a strip of the pictures around it.
        let strip = place.map_or((0, vec![]), |(i, _)| {
            let all: Vec<usize> = (0..pics.len()).filter(|k| pics[*k]).collect();
            let from = (i - 1).saturating_sub(STRIP_EACH_SIDE);
            let to = (i + STRIP_EACH_SIDE).min(all.len());
            let entries = all[from..to]
                .iter()
                .filter_map(|k| self.entries.get(*k).cloned())
                .collect();
            (from + 1, entries)
        });
        self.preview
            .update(cx, |p, cx| p.set_near(near, place, strip, cx));
    }

    pub(super) fn toggle_preview(
        &mut self,
        _: &TogglePreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_on = !self.preview_on;
        // Hidden, what it plays closes and lets go of its file: there'd be no way to see or
        // pause it, and the file can be renamed or deleted.
        if !self.preview_on {
            self.preview.update(cx, |p, cx| {
                p.let_go_media(cx);
                p.focus_shown = false;
            });
            // Closed, the keyboard goes back to the file list: it had the preview's focus handle.
            self.focus(window, cx);
        }
        cx.emit(PaneEvent::Moved);
        self.show_preview(cx);
        // Opened, what it shows takes the keyboard (Space plays a video, arrows step pictures).
        if self.preview_on {
            self.preview.update(cx, |p, cx| p.focus_when_shown(cx));
        }
        cx.notify();
    }

    pub(super) fn toggle_preview_max(
        &mut self,
        _: &ToggleMaximizePreview,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.preview_on {
            return;
        }
        self.preview.update(cx, |p, cx| {
            let max = !p.max;
            p.set_size(p.wide, max, cx);
        });
    }

    /// Shift+Tab: the keyboard crosses between the files and the preview, open beside them.
    pub(super) fn switch_preview_focus(
        &mut self,
        _: &SwitchPreviewFocus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.preview_on {
            return;
        }
        if self.focus.is_focused(window) {
            self.preview.update(cx, |p, cx| p.focus_when_shown(cx));
        } else {
            self.focus(window, cx);
        }
    }
}

/// How many pictures the full screen strip is given on each side of the one shown: it shows 10
/// of them at a time, and its arrows move along these.
const STRIP_EACH_SIDE: usize = 200;
