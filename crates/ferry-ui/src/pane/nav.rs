//! Going around: back, forward, up, opening, and selecting with the mouse and keys.

use super::*;

impl Pane {
    pub(super) fn back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(to) = self.back.pop() {
            let was = self.here();
            if self.return_to(to, cx) {
                self.forward.push(was);
            }
        }
    }

    pub(super) fn forward(&mut self, _: &Forward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(to) = self.forward.pop() {
            let was = self.here();
            if self.return_to(to, cx) {
                self.back.push(was);
            }
        }
    }

    /// Shows `to` again; its search is run again once its folder is listed.
    fn return_to(&mut self, to: Past, cx: &mut Context<Self>) -> bool {
        let there = self.switch(&to.src, to.path, cx);
        if there {
            self.reopen = to.search;
        }
        there
    }

    pub(super) fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.path != "/" {
            let src = self.src.clone();
            self.go(&src, dirname(&self.path), cx);
        }
    }

    pub(super) fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.columns_stale = true;
        self.load(cx);
    }

    pub(super) fn open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = self.joined_pick().cloned() {
            self.open_now(e, true, cx);
        } else if let Some(i) = self.cursor {
            self.open_entry(i, true, cx);
        }
    }

    /// Whether a file of this name opens in the editor rather than its own app.
    /// None when only what's in the file tells (`if_text`): a name with no ending, or one not known.
    pub(crate) fn opens_as_text(name: &str) -> Option<bool> {
        let x = name
            .rsplit_once('.')
            .map(|(_, x)| x.to_lowercase())
            .unwrap_or_default();
        // A request file (.http, .bru…) is sent from the editor.
        if TEXT_EXTS.contains(&x.as_str()) || ferry_core::api::format(name, "").is_some() {
            return Some(true);
        }
        let other = OTHER_EXTS.contains(&x.as_str())
            || crate::preview::is_media(name)
            || crate::preview::is_pdf(name)
            || crate::preview::is_zip(name)
            || crate::preview::is_epub(name)
            || crate::player::plays(name)
            || crate::db::opens(name);
        other.then_some(false)
    }

    /// Does `text` with file `e` when it opens in the editor, else `other`: at once when its name
    /// says, else once it's been read in the background. Another file opened, or another device
    /// shown, before that is done takes its place.
    pub(super) fn if_text(
        &mut self,
        e: Entry,
        text: impl FnOnce(&mut Self, Entry, &mut Context<Self>) + 'static,
        other: impl FnOnce(&mut Self, Entry, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.telling += 1;
        let small = e.size <= crate::file_editor::TEXT_MAX;
        match Self::opens_as_text(&e.name).map(|t| t && small) {
            Some(true) => return text(self, e, cx),
            Some(false) => return other(self, e, cx),
            None if !small => return other(self, e, cx),
            None => {}
        }
        let (asked, src, dev) = (self.telling, self.src.clone(), self.dev.clone());
        cx.spawn(async move |this, cx| {
            let (path, size) = (e.path.clone(), e.size);
            // One that can't be read is left to `other`, which says why.
            let is = cx
                .background_executor()
                .spawn(async move {
                    ferry_core::preview::text::is_text(&dev, &path, size).unwrap_or(false)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.telling != asked || this.src != src {
                    return;
                }
                if is {
                    text(this, e, cx)
                } else {
                    other(this, e, cx)
                }
            });
        })
        .detach();
    }

    /// Opens a folder here; a file in the computer's app for it (a phone's file: a copy of it, so
    /// changes don't go back to the phone). A link on the computer (a symlink, an alias, a Windows
    /// shortcut) opens what it leads to. With `keys` (by the Open command rather than a double
    /// click), a folder opened in the column view gets its first item picked.
    pub(super) fn open_entry(&mut self, i: usize, keys: bool, cx: &mut Context<Self>) {
        let Some(e) = self.entries.get(i).cloned() else {
            return;
        };
        if !self.on_disk() {
            self.open_now(e, keys, cx);
            return;
        }
        let (dev, path) = (self.dev.clone(), e.path.clone());
        cx.spawn(async move |this, cx| {
            // Away from the UI thread: a link on a network disk can take a while.
            let to = cx
                .background_executor()
                .spawn(async move {
                    let t = platform::link_target(&path)?;
                    dev.stat(&t).ok().flatten()
                })
                .await;
            let _ = this.update(cx, |this, cx| this.open_now(to.unwrap_or(e), keys, cx));
        })
        .detach();
    }

    /// Opens `e`, a folder here, a file as `open_file` does.
    fn open_now(&mut self, e: Entry, keys: bool, cx: &mut Context<Self>) {
        if e.dir {
            self.go_into(e.path, keys, cx);
            return;
        }
        // An archive opens as a folder of its files.
        let away = self
            .offline
            .clone()
            .or_else(|| crate::offline::disk_of(&e.path, cx));
        if let Some(disk) = away {
            let words = format!("{disk} isn't connected. Connect it to open {}.", e.name);
            self.tell(words, true, cx);
            return;
        }
        if crate::preview::is_zip(&e.name) {
            self.go_into(ferry_core::inside::folder_of(&e.path), keys, cx);
            return;
        }
        self.open_file(e, cx);
    }

    /// Goes to the folder `path` from the files listed; with `keys`, its first item is picked in
    /// the column view.
    fn go_into(&mut self, path: String, keys: bool, cx: &mut Context<Self>) {
        let src = self.src.clone();
        if keys {
            self.go_picking(&src, path, Arrive::First, cx);
        } else {
            self.go(&src, path, cx);
        }
    }

    /// Whether Open shows file `e` in Ferry (the Editor, a database, a book, the player) rather
    /// than in the computer's app for it, or may, when only what's in it tells.
    pub(super) fn opens_inside(&self, e: &Entry) -> bool {
        (Self::opens_as_text(&e.name) != Some(false) && e.size <= crate::file_editor::TEXT_MAX)
            || crate::db::opens(&e.name)
            || e.name.to_lowercase().ends_with(".epub")
            || crate::player::plays(&e.name)
    }

    /// Opens file `e`: as text in the Editor view, a database, a book or something to play in
    /// the preview, else in the computer's app for it.
    pub(super) fn open_file(&mut self, e: Entry, cx: &mut Context<Self>) {
        self.if_text(
            e,
            |this, e, cx| this.preview_text(e.path, cx),
            Self::open_not_text,
            cx,
        );
    }

    /// Opens file `e`, which the editor doesn't take.
    pub(super) fn open_not_text(&mut self, e: Entry, cx: &mut Context<Self>) {
        if crate::db::opens(&e.name) {
            // In a pane of its own, so the folder stays here.
            cx.emit(PaneEvent::OpenDb(e));
            return;
        }
        if e.name.to_lowercase().ends_with(".epub") {
            self.open_book(e.path, cx);
            return;
        }
        self.open_other(e, cx);
    }

    pub(super) fn db_event(ev: &crate::db::DbEvent, cx: &mut Context<Self>) {
        match ev {
            // The window closes the pane, or, the last one, has it show its files.
            crate::db::DbEvent::Close => cx.emit(PaneEvent::DbClosed),
            crate::db::DbEvent::Kinds(at) => cx.emit(PaneEvent::Kinds(*at)),
            _ => {}
        }
    }

    /// Shows the database file `e` in this pane, in place of its files until it's closed.
    pub(crate) fn open_db(&mut self, e: Entry, cx: &mut Context<Self>) {
        {
            let (dev, mac) = (self.dev.clone(), self.on_disk());
            let v = cx
                .new(|cx| crate::db::DbView::new(dev, self.st.pc.clone(), e.path.clone(), mac, cx));
            let sub = cx.subscribe(&v, |_, _, ev: &crate::db::DbEvent, cx| {
                Self::db_event(ev, cx)
            });
            self.dbv = Some((v.clone(), sub));
            cx.emit(PaneEvent::DbOpened(v, None));
            cx.notify();
        }
    }

    /// Opens file `e`, not text, a database or a book: something to play in the preview, else
    /// in the computer's app for it.
    fn open_other(&mut self, e: Entry, cx: &mut Context<Self>) {
        if crate::player::plays(&e.name) {
            self.play(e, false, cx);
            return;
        }
        self.open_outside(e, cx);
    }

    /// Open file location / Open folder location: a search result's folder in a new tab, with
    /// it picked there.
    pub(super) fn open_location(
        &mut self,
        _: &OpenLocation,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let [e] = self.chosen().as_slice() {
            cx.emit(PaneEvent::OpenLocation(e.path.clone()));
        }
    }

    /// The program picked, which may be an archive that unpacks itself.
    pub(super) fn one_program(&self) -> Option<Entry> {
        match self.chosen().as_slice() {
            [e] if !e.dir && ferry_core::preview::archive::packed::is_program(&e.name) => {
                Some(e.clone())
            }
            _ => None,
        }
    }

    /// Open as archive: the program picked opened as the folder of the RAR or ZIP in it, which is
    /// looked for off the UI thread, or says there's none. The program isn't run.
    pub(super) fn open_as_archive(
        &mut self,
        _: &OpenAsArchive,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(e) = self.one_program() else {
            // From the command palette, whatever is picked.
            self.tell(
                "Pick one program (.exe) to open the archive in it.".into(),
                true,
                cx,
            );
            return;
        };
        let dev = self.dev.clone();
        let from = (self.src.clone(), self.path.clone());
        let to = ferry_core::inside::folder_of(&e.path);
        self.work_run(
            format!("Looking for an archive in {}", e.name),
            move || ferry_core::inside::opens_as(&dev, &e.path).map(|_| (None, None)),
            None,
            move |this, found, cx| {
                // Not when the pane went elsewhere meanwhile.
                if found && (&this.src, &this.path) == (&from.0, &from.1) {
                    this.go_into(to, false, cx);
                }
            },
            false,
            cx,
        );
    }

    /// Open as video: the file picked played in the preview, whatever its name says it is.
    pub(super) fn open_as_video(
        &mut self,
        _: &OpenAsVideo,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let [e] = self.chosen().as_slice()
            && !e.dir
        {
            let e = e.clone();
            self.play(e, true, cx);
        }
    }

    /// Plays file `e` in the preview, which is turned on for it (`as_video`: whatever its name
    /// says it is); without ffmpeg, says why it can't and shows the preview, which can open it
    /// in its app.
    pub(super) fn play(&mut self, e: Entry, as_video: bool, cx: &mut Context<Self>) {
        let ffmpeg = ferry_core::preview::media::ffmpeg::available();
        if !ffmpeg {
            // Said plainly rather than opened elsewhere unasked: the preview has the button.
            self.notice = Some(Notice::Error(
                "Ferry can't play this: ffmpeg isn't installed. The preview can open it in its app."
                    .into(),
            ));
        }
        // The one picked, so the preview shows it.
        match self.entries.iter().position(|x| x.path == e.path) {
            Some(i) if self.selected.len() != 1 || !self.selected.contains(&i) => {
                self.select_only(i, cx)
            }
            _ => {}
        }
        if !self.preview_on {
            self.preview_on = true;
            cx.emit(PaneEvent::Moved);
        }
        self.show_preview(cx);
        if ffmpeg {
            let path = e.path.clone();
            // A file its name says plays is shown as a video already.
            let force = as_video && !crate::player::plays(&e.name);
            self.preview.update(cx, |p, cx| {
                p.play_file(&path, cx);
                if force {
                    p.show_forced(Some(crate::preview::As::Video), cx);
                }
                p.focus_when_shown(cx);
            });
        }
        cx.notify();
    }

    /// Opens file `e` in the computer's app for it.
    pub(super) fn open_outside(&mut self, e: Entry, cx: &mut Context<Self>) {
        let (dev, mac) = (self.dev.clone(), self.on_disk());
        self.work_quiet(
            format!("Opening {}", e.name),
            move || {
                let local = ferry_core::files::local_copy(&dev, mac, &e.path)?;
                platform::open(&local)?;
                Ok(None)
            },
            cx,
        );
    }

    /// Picks the picture `by` pictures on from the one picked (-1: the one before), skipping
    /// other files.
    pub(super) fn step_picture(&mut self, by: isize, cx: &mut Context<Self>) {
        // A file picked inside a ZIP steps among its folder's.
        if self.zip_step(by, cx) {
            return;
        }
        // Media when a video or sound is in the preview, else pictures.
        let media = self.preview.read(cx).showing_media();
        let pics: Vec<bool> = self
            .entries
            .iter()
            .map(|e| super::helpers::steps_to(e, media))
            .collect();
        if let Some(i) = next_picture(&pics, self.cursor, by) {
            self.select_only(i, cx);
            self.scroll_to(i, ScrollStrategy::Center);
        }
    }

    /// Shows the folder's picture at `place` (from 1), as the full screen strip and the
    /// slideshow ask.
    pub(super) fn go_to_picture(&mut self, place: usize, cx: &mut Context<Self>) {
        let at = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| super::helpers::steps_to(e, false))
            .nth(place.saturating_sub(1))
            .map(|(i, _)| i);
        if let Some(i) = at {
            self.select_only(i, cx);
            self.scroll_to(i, ScrollStrategy::Center);
        }
    }

    /// ← and →: in the list, with a picture in the preview, the picture before or after it; in
    /// thumbnails, the tile before or after; in columns, up a folder or into the one picked.
    pub(super) fn arrow(&mut self, by: isize, cx: &mut Context<Self>) {
        // A ZIP picked in the columns takes the arrows into and out of it.
        if self.view == View::Columns && self.zip_key(by, 0, cx) {
            return;
        }
        match self.view {
            View::List if self.preview_shown() && self.preview.read(cx).showing_picture() => {
                self.step_picture(by, cx)
            }
            View::List if self.tree_on() => self.tree_key(by > 0, cx),
            View::Thumbs => self.step(by, false, cx),
            View::Columns if by < 0 => {
                // The first column's folder is as far as ← goes: Backspace (Up) or the path bar
                // go above it.
                let at_root = self
                    .col_root
                    .as_ref()
                    .is_some_and(|(s, r)| *s == self.src && *r == self.path);
                if self.path != "/" && !at_root {
                    let src = self.src.clone();
                    self.go(&src, dirname(&self.path), cx);
                }
            }
            View::Columns => {
                match self
                    .cursor
                    .and_then(|i| self.entries.get(i))
                    .filter(|e| e.dir)
                {
                    Some(e) => {
                        let path = e.path.clone();
                        self.go_into(path, true, cx);
                    }
                    None => cx.propagate(),
                }
            }
            _ => cx.propagate(),
        }
    }

    /// Brings item `i` into view: in thumbnails, its row.
    pub(super) fn scroll_to(&self, i: usize, how: ScrollStrategy) {
        let item = match self.view {
            // Grouped thumbnails: the first slot of its row.
            View::Thumbs => match self.tile_slots() {
                Some(slots) => slots
                    .iter()
                    .position(|s| matches!(s, super::view::thumbs::Slot::Tiles(a, b) if (*a..*b).contains(&i)))
                    .unwrap_or(0),
                None => i / self.per_row(),
            },
            // The list's (or the column's) row, past the headings before it.
            View::List | View::Columns => self
                .rows
                .iter()
                .position(|r| *r == Row::Item(i))
                .unwrap_or(i),
            View::Code => i,
        };
        // Clear of the folders it's in, which stay at the top.
        let over = if self.tree_on() {
            self.depth(i).min(crate::sticky::MOST)
        } else {
            0
        };
        self.scroll.scroll_to_item_with_offset(item, how, over);
    }

    pub(super) fn select_only(&mut self, i: usize, cx: &mut Context<Self>) {
        self.selected = BTreeSet::from([i]);
        self.joined = None;
        (self.cursor, self.anchor) = (Some(i), Some(i));
        self.show_preview(cx);
        cx.notify();
    }

    /// The items from the anchor to `i`, where the cursor goes; `i` alone, the anchor from now
    /// on, when there's none.
    fn range_to(&mut self, i: usize) -> std::ops::RangeInclusive<usize> {
        let from = *self.anchor.get_or_insert(i);
        self.cursor = Some(i);
        from.min(i)..=from.max(i)
    }

    /// Moves the cursor `by` items (a row of tiles for ↑ ↓ in thumbnails), picking it, or with
    /// `extend` all from the anchor to it.
    fn step(&mut self, by: isize, extend: bool, cx: &mut Context<Self>) {
        let Some(i) = stepped(self.cursor, by, self.entries.len()) else {
            return;
        };
        if extend {
            self.selected = self.range_to(i).collect();
            self.joined = None;
            self.show_preview(cx);
            cx.notify();
        } else {
            self.select_only(i, cx);
        }
        self.scroll_to(
            i,
            if by > 0 {
                ScrollStrategy::Bottom
            } else {
                ScrollStrategy::Top
            },
        );
    }

    /// How far ↓ (`down`) or ↑ moves the cursor: an item, a row of tiles, or in grouped
    /// thumbnails to the same place in the row below or above.
    fn vertical(&self, down: bool) -> isize {
        if let (Some(slots), Some(i)) = (self.tile_slots(), self.cursor) {
            return match super::view::thumbs::slot_step(&slots, i, down) {
                Some(to) => to as isize - i as isize,
                None => 0,
            };
        }
        if down { self.line() } else { -self.line() }
    }

    /// ↑ and ↓: an item, or in thumbnails a row of them.
    fn line(&self) -> isize {
        if self.view == View::Thumbs {
            self.per_row() as isize
        } else {
            1
        }
    }

    pub(super) fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        // In a ZIP's columns, the next item in its column.
        if !(self.view == View::Columns && self.zip_key(0, 1, cx)) {
            self.step(self.vertical(true), false, cx);
        }
    }

    pub(super) fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        if !(self.view == View::Columns && self.zip_key(0, -1, cx)) {
            self.step(self.vertical(false), false, cx);
        }
    }

    pub(super) fn extend_next(&mut self, _: &ExtendNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(self.vertical(true), true, cx);
    }

    pub(super) fn extend_prev(&mut self, _: &ExtendPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(self.vertical(false), true, cx);
    }

    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = (0..self.entries.len()).collect();
        self.joined = None;
        // ⇧↑ then takes the last away.
        (self.anchor, self.cursor) = (
            self.selected.first().copied(),
            self.selected.last().copied(),
        );
        self.show_preview(cx);
        cx.notify();
    }

    /// A click on row `i`: selects it, adds or takes it away (⌘ or Ctrl), or selects from the
    /// anchor to it (shift; with ⌘ or Ctrl too, adding those). A double click opens it, unless
    /// one of those keys is held: then it's two clicks.
    pub(super) fn click_row(&mut self, i: usize, ev: &ClickEvent, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Activated);
        // The end of a rectangle drawn from this item's row: what it touched is selected.
        if self.banding() {
            return;
        }
        self.joined = None;
        let m = ev.modifiers();
        if ev.click_count() >= 2 && !m.shift && !m.secondary(cx) {
            self.open_entry(i, false, cx);
            return;
        }
        if m.shift {
            let range = self.range_to(i);
            if !m.secondary(cx) {
                self.selected.clear();
            }
            self.selected.extend(range);
        } else if m.secondary(cx) {
            if !self.selected.remove(&i) {
                self.selected.insert(i);
            }
            (self.cursor, self.anchor) = (Some(i), Some(i));
        } else {
            self.select_only(i, cx);
            return;
        }
        self.show_preview(cx);
        cx.notify();
    }

    /// A column was clicked, or Shift+clicked (`next`): sorts by it, or by it second.
    pub(super) fn sort_by(&mut self, key: SortKey, next: bool, cx: &mut Context<Self>) {
        let sort = if next {
            self.sort.shift_clicked(key)
        } else {
            self.sort.clicked(key)
        };
        self.set_sort(sort, cx);
    }

    /// Whether the folder has items not read yet (`got`).
    pub(super) fn more(&self) -> bool {
        self.got < self.total
    }

    /// Reads the folder's next page and adds it to the list.
    pub(super) fn load_more(&mut self, cx: &mut Context<Self>) {
        if !self.more() || self.loading || self.loading_more || self.found.is_some() {
            return;
        }
        self.loading_more = true;
        cx.notify();
        let (dev, path, hidden, sort) =
            (self.dev.clone(), self.path.clone(), self.hidden, self.sort);
        let (asked, offset) = (self.asked, self.got);
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    folder::read_page(&dev, &path, hidden, offset, PAGE, sort).map(|mut p| {
                        folder::sort(&mut p.entries, sort);
                        p
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Went somewhere else meanwhile.
                if this.asked != asked {
                    return;
                }
                this.loading_more = false;
                match read {
                    Ok(page) => {
                        this.got = if page.read == 0 {
                            this.total
                        } else {
                            offset + page.read
                        };
                        this.total = page.total;
                        let picked = this.picked();
                        // The server sends pages in order, each sorted in the background, so
                        // they follow on; only an odd one out sorts the whole list again.
                        let follows = match (this.all.last(), page.entries.first()) {
                            (Some(a), Some(b)) => {
                                folder::compare(a, b, sort) != std::cmp::Ordering::Greater
                            }
                            _ => true,
                        };
                        this.all.extend(page.entries);
                        this.code_rows = None;
                        if !follows || this.sort != sort {
                            folder::sort(&mut this.all, this.sort);
                        }
                        this.refilter();
                        this.read_tags(cx);
                        this.pick_again(picked);
                    }
                    Err(e) => this.notice = Some(Notice::Error(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Under a folder listed a page at a time: how many are here, and Load more.
    pub(super) fn more_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.more() || self.found.is_some() {
            return None;
        }
        let t = theme(cx);
        let words = if self.loading_more {
            "Loading more…".to_string()
        } else {
            format!("{} of {}", grouped(self.got), grouped(self.total))
        };
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .px_3()
                .py_1p5()
                .border_t_1()
                .border_color(t.line)
                .text_xs()
                .text_color(t.muted)
                .child(div().flex_1().child(words))
                .when(!self.loading_more, |d| {
                    d.child(word_button(
                        "load-more",
                        None,
                        format!("Load {} more", grouped(PAGE)),
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.load_more(cx)),
                    ))
                }),
        )
    }

    /// Sorts the list by `sort`, keeping the same files picked.
    pub(super) fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.sort = sort;
        // Only part of the folder is here: the server sorts it, from the start.
        if self.more() {
            self.load(cx);
            return;
        }
        folder::sort(&mut self.all, self.sort);
        self.code_rows = None;
        for es in self.kids.values_mut().flatten() {
            folder::sort(es, self.sort);
        }
        // What a search found is sorted as it's laid out, once what's picked is known by path.
        self.rearrange();
        cx.notify();
    }
}
