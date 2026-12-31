//! The filter line, searching the subfolders, kind, size and time, and fsd's results shown in a tab.

use super::*;
use crate::widgets::Named as _;

/// A folder with up to this many items is filtered at each key; a bigger one once typing pauses
/// for `FILTER_DELAY` ms.
const FILTER_AT_ONCE: usize = 2000;
const FILTER_DELAY: u64 = 180;
/// How long typing must pause before an Everything or fsd server's index is searched: each
/// search is a request to the server.
const SEARCH_DELAY: u64 = 500;
/// What the filter box says while it's empty.
pub(super) const FILTER_HINT: &str = "Filter by name; Enter searches the subfolders too";

impl Pane {
    /// Shows what fsd found for `query` (anywhere on the computer) in place of the folder, once
    /// the folder being listed is in; `next`, where fsd's next page starts, for Load more.
    pub fn show_found(
        &mut self,
        query: String,
        found: Vec<Entry>,
        next: Option<u32>,
        took: Option<std::time::Duration>,
        cx: &mut Context<Self>,
    ) {
        if self.loading {
            self.pending_found = Some((query, found, next, took));
        } else {
            self.put_found(query, found, next, took);
        }
        cx.notify();
    }

    /// Opens again what a tab put back from the last run showed (`reopen`): its search, run
    /// again with fsd; its database file; or its kept connection, connected again.
    pub(super) fn reopen_now(&mut self, r: Reopen, cx: &mut Context<Self>) {
        let asked = self.asked;
        match r {
            Reopen::Search(q) => {
                // A Search tab from the start, empty while fsd answers.
                self.found = Some((q.clone(), false));
                self.found_took = None;
                self.global = Some(q.clone());
                self.found_next = None;
                self.found_all.clear();
                self.place(vec![]);
                self.searching = true;
                cx.spawn(async move |this, cx| {
                    let ask = q.clone();
                    let got = cx
                        .background_executor()
                        .spawn(async move {
                            // Run again just after a change made from the tab, fsd may not have
                            // seen it yet: what's gone isn't shown.
                            crate::palette::timed(|| fsd_find(&ask, 0)).map(
                                |((mut found, next), took)| {
                                    // A disk that isn't connected keeps its files.
                                    let mut away = None;
                                    found.retain(|e| {
                                        platform::native(&e.path).exists()
                                            || crate::offline::holding(
                                                away.get_or_insert_with(crate::offline::disks),
                                                &e.path,
                                            )
                                            .is_some()
                                    });
                                    (found, next, took)
                                },
                            )
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.asked != asked {
                            return;
                        }
                        this.searching = false;
                        match got {
                            Ok((found, next, took)) => this.put_found(q, found, next, Some(took)),
                            Err(e) => {
                                this.notice = Some(Notice::Error(format!(
                                    "Couldn't search for {q} again: {e}"
                                )))
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Reopen::Listed(l) => {
                // What's still there of it, as it is now; the same list stays shown until then.
                if self.listed.is_none() {
                    self.found_all.clear();
                    self.place(vec![]);
                }
                self.found = Some((l.title.to_string(), true));
                self.found_took = None;
                self.listed = Some(l.clone());
                self.searching = true;
                let dev = self.dev.clone();
                cx.spawn(async move |this, cx| {
                    let paths = l.paths.clone();
                    let got = cx
                        .background_executor()
                        .spawn(async move {
                            paths
                                .iter()
                                .filter_map(|p| dev.stat(p).transpose())
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.asked != asked {
                            return;
                        }
                        this.searching = false;
                        match got {
                            Ok(found) => {
                                this.found_all = found;
                                this.rearrange();
                                this.read_tags(cx);
                            }
                            Err(e) => {
                                this.notice = Some(Notice::Error(format!(
                                    "Couldn't list “{}” again: {e}",
                                    l.title
                                )))
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Reopen::SearchHere(q) => self.search_here_for(q, cx),
            Reopen::DbFile(path) if self.src == "pc" => {
                let name = basename(&path).to_string();
                // Here, not beside, as opening it from the list does.
                self.open_db(
                    Entry {
                        name,
                        path,
                        dir: false,
                        size: 0,
                        mtime: 0,
                        hidden: false,
                    },
                    cx,
                );
            }
            Reopen::DbFile(_) => {}
            Reopen::One(what) => self.open_one(what, cx),
            Reopen::DbConn(saved) => {
                // Forgotten since: nothing to connect to.
                if !crate::settings::prefs_ref(cx).db_conns.contains(&saved) {
                    return;
                }
                let title = saved.title();
                self.notice = Some(Notice::Working(format!("Connecting to “{title}” again")));
                let mac = self.st.pc.clone();
                cx.spawn(async move |this, cx| {
                    let s = saved.clone();
                    let got = cx
                        .background_executor()
                        .spawn(async move { crate::db::connect::reconnect(&s, mac) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.notice = None;
                        if this.asked != asked {
                            return;
                        }
                        match got {
                            Ok((session, allow)) => {
                                let driver = saved.driver.clone();
                                let dir = saved.scripts_dir();
                                this.open_db_session(session, allow, title, driver, dir, cx);
                                if let Some(v) = this.db_view().cloned() {
                                    cx.emit(PaneEvent::DbOpened(v, Some(saved)));
                                }
                            }
                            Err(e) => {
                                this.notice = Some(Notice::Error(format!(
                                    "Couldn't connect to “{title}” again ({}). Connect from \
                                     the Developer view.",
                                    e.trim_end_matches('.')
                                )))
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    pub(super) fn put_found(
        &mut self,
        query: String,
        found: Vec<Entry>,
        next: Option<u32>,
        took: Option<std::time::Duration>,
    ) {
        let complete = next.is_none();
        self.found_took = took;
        self.found = Some((query.clone(), complete));
        self.found_next = next;
        self.loading_more = false;
        self.in_folder = None;
        self.listed = None;
        self.global = Some(query.clone());
        // Rows too, or the list would index past a shorter result.
        self.found_all = found;
        self.place_found();
        self.pick_none();
        self.cursor = None;
        self.say_found();
    }

    /// How many fsd found, in the notice over a Search tab.
    fn say_found(&mut self) {
        let Some(query) = self.global.clone() else {
            return;
        };
        self.notice = Some(Notice::Found(
            format!(
                "{} found on this computer for {query}{}.",
                grouped(self.found_all.len() as u64),
                if self.found_next.is_none() {
                    ""
                } else {
                    " (the first ones)"
                }
            ),
            query,
        ));
    }

    /// Adds fsd's next page of a Search tab's results to it.
    pub(super) fn load_found_more(&mut self, cx: &mut Context<Self>) {
        let (Some(q), Some(offset), false) =
            (self.global.clone(), self.found_next, self.loading_more)
        else {
            return;
        };
        self.loading_more = true;
        cx.notify();
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn({
                    let q = q.clone();
                    async move { crate::palette::timed(|| fsd_find(&q, offset)) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked || this.global.as_deref() != Some(&q) {
                    return;
                }
                this.loading_more = false;
                match got {
                    Ok(((more, next), took)) => {
                        this.found_took = this.found_took.map(|t| t + took);
                        this.put_more_found(q, more, next);
                    }
                    Err(e) => this.notice = Some(Notice::Error(format!("Couldn't load more: {e}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The next page of the results for `q`, sorted in among those listed: the same files stay
    /// picked.
    pub(super) fn put_more_found(&mut self, q: String, more: Vec<Entry>, next: Option<u32>) {
        // Seen already when the index changed between the pages.
        let had: std::collections::HashSet<String> =
            self.found_all.iter().map(|e| e.path.clone()).collect();
        self.found_all
            .extend(more.into_iter().filter(|e| !had.contains(&e.path)));
        self.found_next = next;
        self.found = Some((q, next.is_none()));
        self.rearrange();
        self.say_found();
    }

    /// Under a Search tab's results while fsd has more: Load more, the list's width.
    pub(super) fn found_more_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        self.found_next.filter(|_| self.global.is_some())?;
        let t = theme(cx);
        Some(
            div()
                .flex_none()
                .flex()
                .px_2()
                .py_1p5()
                .border_t_1()
                .border_color(t.line)
                .text_xs()
                .debug_selector(|| "found-more".into())
                .child(crate::widgets::wide_word_button(
                    "found-more",
                    if self.loading_more {
                        "Loading more…".to_string()
                    } else {
                        format!("Load {} more", grouped(FSD_PAGE as u64))
                    },
                    t,
                    cx.listener(|this, _, _, cx| this.load_found_more(cx)),
                )),
        )
    }

    /// Shows files listed by a script (`ferry.show`) or by their tag in place of the folder, which needn't have been
    /// read first: none of it is seen.
    /// `from` says where the list came from, beside its title.
    pub fn show_listed(
        &mut self,
        list: ferry_core::scripts::Shown,
        from: impl Into<gpui::SharedString>,
        cx: &mut Context<Self>,
    ) {
        // The listing this overtakes is dropped.
        self.asked += 1;
        self.loading = false;
        self.loading_more = false;
        self.searching = false;
        self.global = None;
        self.in_folder = None;
        self.found = Some((list.title.clone(), true));
        self.found_took = None;
        self.listed = Some(Listed {
            title: list.title.into(),
            from: from.into(),
            paths: Arc::new(list.entries.iter().map(|e| e.path.clone()).collect()),
        });
        self.found_all = list.entries;
        self.place_found();
        self.read_tags(cx);
        self.pick_none();
        self.cursor = None;
        cx.emit(PaneEvent::Moved);
        cx.notify();
    }

    /// Writes everything fsd finds for the search shown (not only the first ones listed) to an
    /// Everything file list (.efu), where the user picks.
    #[cfg(feature = "fsd")]
    pub(crate) fn save_found(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.global.clone() else {
            return;
        };
        let home = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let to = crate::browse::new_path(cx, &home, Some("Found.efu"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(file))) = to.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(Notice::Working("Saving the file list".into()));
                cx.notify();
            });
            let f = file.clone();
            let done = cx
                .background_executor()
                .spawn(async move { ferry_core::fsd::save_efu(&text, &f) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(match done {
                    Ok(n) => Notice::Done(format!(
                        "Saved {} files and folders to {}.",
                        grouped(n),
                        platform::shown_native(&file)
                    )),
                    Err(e) => Notice::Error(e),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// What's shown again: the filter's matches, without the same items when only differences
    /// are wanted.
    pub(super) fn refilter(&mut self) {
        let (mut v, bad) = filtered(&self.all, &self.filter_text, self.filter_opts);
        self.bad_filter = bad;
        if self.narrow != (0, 0, 0) && self.filter.is_some() {
            let now = chrono::Utc::now().timestamp();
            v.retain(|e| ferry_core::files::find::narrowed_to(e, self.narrow, now));
        }
        if let (true, Some((_, m))) = (self.diff_only, &self.cmp) {
            v.retain(|e| m.get(&e.name).is_none_or(|x| *x != "same"));
        }
        self.place(v);
    }

    /// What the search found, narrowed by the kind, size and time chosen, and by the filter's
    /// words when those aren't what was searched for.
    pub(super) fn found_shown(&self) -> Vec<Entry> {
        let mut v = if self.is_from_anywhere() {
            filtered(&self.found_all, &self.filter_text, self.filter_opts).0
        } else {
            self.found_all.clone()
        };
        folder::sort(&mut v, self.sort);
        if self.narrow != (0, 0, 0) {
            let now = chrono::Utc::now().timestamp();
            v.retain(|e| ferry_core::files::find::narrowed_to(e, self.narrow, now));
        }
        v
    }

    /// Shows what the search found (`found_shown`).
    pub(super) fn place_found(&mut self) {
        if self.is_from_anywhere() {
            self.bad_filter = filtered(&[], &self.filter_text, self.filter_opts).1;
        }
        let v = self.found_shown();
        self.place(v);
    }

    /// Whether the list shows as a tree now: in the list view, what a search found too.
    pub(super) fn tree_on(&self) -> bool {
        self.tree && self.view == View::List
    }

    /// Shows `v`: with open folders' items under them in the tree, else grouped.
    fn place(&mut self, mut v: Vec<Entry>) {
        // The Editor's tree lists what's shown too.
        self.code_rows = None;
        self.sort_by_tags(&mut v);
        if self.tree_on() {
            let (es, places) = folder::tree(&v, &self.kids);
            self.rows = (0..es.len()).map(Row::Item).collect();
            self.entries = es;
            self.places = places;
            self.folded_out = 0;
        } else {
            let rows = match self.group {
                Group::Tags => folder::group_by(&mut v, |e| self.tagged.group(&e.path)),
                g => folder::group_rows(&mut v, g, chrono::Local::now()),
            };
            if self.folded.1 != self.path {
                self.folded = (Default::default(), self.path.clone());
            }
            // The list, thumbnails and columns have headings to open a group again with.
            let n = v.len();
            // In the columns, the folder picked (listed in the next column) stays in sight.
            let keep = match &self.next_col {
                Some((d, _)) if self.view == View::Columns => Some(d.clone()),
                _ => None,
            };
            (self.rows, self.entries) = if self.view != View::Code && !self.folded.0.is_empty() {
                folder::fold(rows, v, &self.folded.0, keep.as_deref())
            } else {
                (rows, v)
            };
            self.folded_out = n - self.entries.len();
            self.places.clear();
        }
    }

    /// Opens or closes the group headed `name`; with `all`, every group, as `name`'s goes.
    pub(super) fn toggle_group(&mut self, name: String, all: bool, cx: &mut Context<Self>) {
        let close = !self.folded.0.contains(&name);
        if all {
            let heads = self.rows.iter().filter_map(|r| match r {
                Row::Head(h, _) => Some(h.clone()),
                Row::Item(_) => None,
            });
            self.folded.0 = if close {
                heads.collect()
            } else {
                Default::default()
            };
        } else if close {
            self.folded.0.insert(name);
        } else {
            self.folded.0.remove(&name);
        }
        self.rearrange();
        cx.notify();
    }

    /// Whether the group headed `name` is open.
    pub(super) fn group_open(&self, name: &str) -> bool {
        !self.folded.0.contains(name)
    }

    /// Lays the items out again (a folder opened or closed, grouped, sorted), keeping the same
    /// ones picked where they still are.
    pub(super) fn rearrange(&mut self) {
        let picked = self.picked();
        // From what the search found, not the rows shown: in the tree those have the open
        // folders' items among them.
        if self.found.is_some() {
            self.place_found();
        } else {
            self.refilter();
        }
        self.pick_again(picked);
    }

    /// Shows the list as a tree, or not.
    pub(super) fn set_tree(&mut self, on: bool, cx: &mut Context<Self>) {
        self.tree = on;
        if !on {
            self.kids.clear();
        }
        self.rearrange();
        cx.emit(PaneEvent::Moved);
        cx.notify();
    }

    /// Groups the list by `g`.
    pub(super) fn set_group(&mut self, g: Group, cx: &mut Context<Self>) {
        self.group = g;
        self.folded.0.clear();
        self.col_folded.clear();
        self.rearrange();
        self.group_columns();
        cx.emit(PaneEvent::Moved);
        cx.notify();
    }

    /// Opens or closes folder `path` in the tree. Closing it closes the folders in it, and picks
    /// it in place of what was picked in it. One whose only item is a folder is opened down to
    /// where there's more than one, all on its row.
    pub(super) fn toggle_kids(&mut self, path: String, cx: &mut Context<Self>) {
        if self.kids.contains_key(&path) {
            let under = format!("{}/", path.trim_end_matches('/'));
            let inside = self.chosen().iter().any(|e| e.path.starts_with(&under));
            folder::close_kids(&mut self.kids, &path);
            self.rearrange();
            if inside && self.selected.is_empty() {
                let at = Some(path.clone());
                if let Some(i) = self.entries.iter().position(|e| folder::opens_as(e) == at) {
                    self.select_only(i, cx);
                }
            }
            cx.notify();
            return;
        }
        self.kids.insert(path.clone(), None);
        let (dev, hidden, sort, of) = (
            self.dev.clone(),
            self.hidden,
            self.sort,
            self.kids_of.clone(),
        );
        cx.spawn(async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_executor()
                    .spawn(async move {
                        folder::read_down(&path, |p| {
                            let mut es = folder::read_with(&dev, p, hidden)?;
                            folder::sort(&mut es, sort);
                            Ok(es)
                        })
                    })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                // Closed, or the pane went elsewhere, meanwhile.
                if this.kids_of != of || !matches!(this.kids.get(&path), Some(None)) {
                    return;
                }
                match read {
                    Ok(read) => {
                        for (path, es) in read {
                            this.kids.insert(path, Some(es));
                        }
                        this.read_tags(cx);
                    }
                    Err(e) => {
                        this.kids.remove(&path);
                        this.notice = Some(Notice::Error(e));
                    }
                }
                let on_it = |e: Entry| e.path == path;
                let alone = this.selected.len() == 1 && this.chosen().into_iter().any(on_it);
                this.rearrange();
                // Joined with what's in it: its row is still the one picked.
                if alone
                    && this.selected.is_empty()
                    && let Some(i) = this.row_over(&path)
                {
                    this.select_only(i, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The row the folder `path` of the tree is joined with, when it has none of its own.
    fn row_over(&self, path: &str) -> Option<usize> {
        self.places
            .iter()
            .position(|p| p.over.iter().any(|o| o.path == path))
    }

    /// What the arrow at row `i` of the tree opens or closes, and whether it's open: the item,
    /// or once that's open, the outermost of the folders joined with it.
    pub(super) fn turns(&self, i: usize) -> Option<(String, bool)> {
        let at = folder::opens_as(self.entries.get(i)?);
        let open = at.as_ref().is_some_and(|a| self.kids.contains_key(a));
        let head = self.places.get(i).and_then(|p| p.over.first());
        match (at, head) {
            (Some(at), _) if !open => Some((at, false)),
            (_, Some(head)) => Some((head.path.clone(), true)),
            (at, None) => at.map(|at| (at, true)),
        }
    }

    /// → and ← in the tree: open a folder, or go to its first item; close it, or go to the folder
    /// the item is in.
    pub(super) fn tree_key(&mut self, right: bool, cx: &mut Context<Self>) {
        let Some((i, e)) = self
            .cursor
            .and_then(|i| self.entries.get(i).map(|e| (i, e.clone())))
        else {
            return;
        };
        // An archive opens as its folder.
        let at = folder::opens_as(&e);
        let open = at.as_ref().is_some_and(|a| self.kids.contains_key(a));
        if let (true, Some(at)) = (right, at.clone()) {
            if !open {
                self.toggle_kids(at, cx);
            } else if self.depth(i + 1) > self.depth(i) {
                self.select_only(i + 1, cx);
                self.scroll_to(i + 1, ScrollStrategy::Bottom);
            }
        } else if !right {
            let head = self.places.get(i).and_then(|p| p.over.first());
            if let Some(head) = head.map(|h| h.path.clone()) {
                self.toggle_kids(head, cx);
            } else if let (true, Some(at)) = (open, at) {
                self.toggle_kids(at, cx);
            } else if let Some(j) = (0..i).rev().find(|j| self.depth(*j) < self.depth(i)) {
                self.select_only(j, cx);
                self.scroll_to(j, ScrollStrategy::Top);
            }
        }
    }

    /// How deep row `i` of the tree is; 0 past its end.
    pub(super) fn depth(&self, i: usize) -> usize {
        self.places.get(i).map_or(0, |p| p.depth)
    }

    /// Opens an empty filter box to search all of server `name`, whose top folder is shown: the
    /// sidebar's Search all of it. Not for the Editor view, which has no filter box.
    pub fn search_all(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_filter(cx);
        self.find(&Find, window, cx);
        if let Some((f, _)) = &self.filter {
            f.update(cx, |f, _| f.set_hint(format!("Search all of {name}")));
        }
    }

    /// The filter box's own words when it's empty, the server it was opened to search left.
    pub(super) fn plain_filter_hint(&self, cx: &mut Context<Self>) {
        if let Some((f, _)) = &self.filter {
            f.update(cx, |f, _| f.set_hint(FILTER_HINT));
        }
    }

    /// Opens the filter box (or goes back to it), as ⌘F does.
    pub(super) fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((f, _)) = &self.filter {
            window.focus(&f.focus_handle(cx), cx);
            return;
        }
        let text = self.filter_text.clone();
        let field = cx.new(|cx| {
            let mut f = TextField::new(&text, 0..text.len(), cx);
            f.set_hint(FILTER_HINT);
            f.set_bare();
            f
        });
        let sub = cx.subscribe_in(
            &field,
            window,
            |this, _, ev: &FieldEvent, window, cx| match ev {
                FieldEvent::Changed(text) => this.typed(text.clone(), cx),
                FieldEvent::Submit(text) => this.search(text.trim().to_string(), cx),
                FieldEvent::Cancel if this.narrow_menu.take().is_some() => cx.notify(),
                FieldEvent::Cancel => {
                    this.close_filter(cx);
                    this.focus(window, cx);
                }
            },
        );
        window.focus(&field.focus_handle(cx), cx);
        self.filter = Some((field, sub));
        cx.notify();
    }

    /// The filter box's text changed. A big folder is filtered once typing pauses, not at each
    /// key; on an Everything or fsd server a longer pause also searches its index under the
    /// folder, as Enter does. Clearing the box shows the whole folder at once.
    fn typed(&mut self, text: String, cx: &mut Context<Self>) {
        self.filter_text = text;
        self.filter_edits += 1;
        let edit = self.filter_edits;
        // A search running is for the words before: its answer is dropped.
        if self.searching && !self.is_from_anywhere() {
            self.asked += 1;
            self.searching = false;
        }
        let blank = self.filter_text.trim().is_empty();
        let indexed = matches!(self.dev.kind(), "everything" | "fsd") && !self.is_from_anywhere();
        if blank || self.all.len() <= FILTER_AT_ONCE {
            self.apply_filter(cx);
        }
        if blank {
            return;
        }
        let wait = |ms| std::time::Duration::from_millis(ms);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait(FILTER_DELAY)).await;
            let more = this.update(cx, |this, cx| {
                if this.filter_edits != edit {
                    return false;
                }
                if this.all.len() > FILTER_AT_ONCE {
                    this.apply_filter(cx);
                }
                indexed
            });
            if !matches!(more, Ok(true)) {
                return;
            }
            cx.background_executor()
                .timer(wait(SEARCH_DELAY - FILTER_DELAY))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.filter_edits == edit && this.filter.is_some() {
                    let q = this.filter_text.trim().to_string();
                    this.search(q, cx);
                }
            });
        })
        .detach();
    }

    /// Shows what the filter box's text matches in the folder, from the top.
    pub(super) fn apply_filter(&mut self, cx: &mut Context<Self>) {
        self.filter_results_or_folder();
        self.pick_none();
        self.cursor = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.show_preview(cx);
        cx.notify();
    }

    /// The filter's words on results from anywhere, which stay; else on the folder, its search
    /// ended.
    fn filter_results_or_folder(&mut self) {
        if self.is_from_anywhere() && self.found.is_some() {
            self.place_found();
            return;
        }
        self.found = None;
        self.in_folder = None;
        self.refilter();
    }

    /// Takes the filter away: the whole folder shows again.
    pub(super) fn close_filter(&mut self, cx: &mut Context<Self>) {
        self.filter = None;
        self.narrow_menu = None;
        // The kind, size and date chosen go too: shown again, the filter starts afresh.
        self.narrow = (0, 0, 0);
        self.filter_text.clear();
        self.bad_filter = None;
        self.filter_results_or_folder();
        self.pick_none();
        self.cursor = None;
        cx.notify();
    }

    /// Searches for `q` typed in the address box, as Enter in the filter box does, the tab a
    /// Search tab from now on. Back goes to what it showed.
    pub(super) fn search_typed(&mut self, q: String, cx: &mut Context<Self>) {
        let was = self.here();
        self.back.push(was);
        self.forward.clear();
        self.global = None;
        self.listed = None;
        self.search_here_for(q, cx);
        // The tab is kept with its search.
        cx.emit(PaneEvent::Moved);
    }

    fn search_here_for(&mut self, q: String, cx: &mut Context<Self>) {
        self.set_filter_text(&q, cx);
        self.in_folder = Some(q.clone());
        self.search(q, cx);
    }

    /// Puts `text` in the filter, and in its box when that's open.
    pub(super) fn set_filter_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.filter_text = text.to_string();
        if let Some((f, _)) = &self.filter {
            f.clone().update(cx, |f, cx| f.set_text(text, cx));
        }
    }

    /// Searches the folder and its subfolders for names with `text` in them (* and ? match any run
    /// of characters and any one): an Everything server's own index when it has one, else by
    /// walking the folders (ferry-core's `files::find`).
    pub(super) fn search(&mut self, text: String, cx: &mut Context<Self>) {
        // These aren't the folder's, so its subfolders aren't where to look: they're narrowed.
        if self.is_from_anywhere() {
            self.apply_filter(cx);
            return;
        }
        // With a kind, size or date chosen, no name is needed: everything of it is looked for.
        if text.is_empty() && self.narrow == (0, 0, 0) {
            return;
        }
        if self.in_folder.is_some() {
            self.in_folder = Some(text.clone()).filter(|q| !q.is_empty());
        }
        let narrow = self.narrow;
        let (dev, dir) = (self.dev.clone(), self.path.clone());
        self.searching = true;
        // This one is the current request: the listing it overtakes won't clear its flags.
        self.loading = false;
        self.loading_more = false;
        self.asked += 1;
        let asked = self.asked;
        cx.notify();
        let q = text.clone();
        let o = self.filter_opts;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    crate::palette::timed(|| {
                        match dev.search(&dir, &q, o.regex, o.case, false, SEARCH_MAX) {
                            Some(r) => r.map_err(|e| e.to_string()),
                            None => {
                                use ferry_core::files::find::Query;
                                let query = if o == Default::default() {
                                    Query::text(&q)
                                } else {
                                    Query::Filter(
                                        ferry_core::find::NameFilter::new(&q, o)
                                            .map_err(|e| format!("Not a pattern: {e}"))?,
                                    )
                                };
                                // The kind, size and date are taken while looking, so the first
                                // ones found all fit them as well as the name.
                                let now = chrono::Utc::now().timestamp();
                                let keep = |e: &ferry_core::device::Entry| {
                                    query.fits(&e.name)
                                        && ferry_core::files::find::narrowed_to(e, narrow, now)
                                };
                                if let Some(found) = indexed(&dev, &dir, &q, o, narrow, &keep) {
                                    return Ok(found);
                                }
                                let m = ferry_core::files::find::find_where(
                                    &dev,
                                    &dir,
                                    keep,
                                    false,
                                    SEARCH_MAX,
                                    SEARCH_TIME,
                                );
                                Ok((m.entries, m.complete))
                            }
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.searching = false;
                match found {
                    Ok(((mut entries, complete), took)) => {
                        this.found_took = Some(took);
                        folder::sort(&mut entries, this.sort);
                        this.found = Some((text, complete));
                        this.found_all = entries;
                        this.place_found();
                        this.read_tags(cx);
                        this.pick_none();
                        this.cursor = None;
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(e) => this.notice = Some(Notice::Error(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Turns a find option of the filter on or off: the folder is filtered (or searched) again.
    fn flip_filter_opt(
        &mut self,
        flip: fn(&mut ferry_core::find::FindOpts),
        cx: &mut Context<Self>,
    ) {
        flip(&mut self.filter_opts);
        if self.is_from_anywhere() {
            self.filter_results_or_folder();
        } else if self.found.is_some() {
            let q = self.filter_text.trim().to_string();
            self.search(q, cx);
        } else {
            self.refilter();
        }
        cx.notify();
    }

    pub(super) fn filter_line(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (field, _) = self.filter.as_ref()?;
        let t = theme(cx);
        let words = if self.searching {
            Some("Searching…".to_string())
        } else {
            self.found.as_ref().map(|_| {
                // What was found, not the open folders' items under it in the tree.
                let n = self.entries.len() - self.places.iter().filter(|p| p.depth > 0).count();
                format!("{n} found")
            })
        };
        // The field, with its find options inside its box.
        let field_box = crate::widgets::search_box(field, self.bad_filter.is_some(), window, cx)
            .flex_1()
            .min_w(px(160.))
            .children(
                [
                    (
                        "filter-case",
                        "Aa",
                        "Match case",
                        self.filter_opts.case,
                        (|o| o.case = !o.case) as fn(&mut ferry_core::find::FindOpts),
                    ),
                    (
                        "filter-word",
                        "ab",
                        "Match whole word",
                        self.filter_opts.word,
                        |o| o.word = !o.word,
                    ),
                    (
                        "filter-regex",
                        ".*",
                        "Use regular expression",
                        self.filter_opts.regex,
                        |o| o.regex = !o.regex,
                    ),
                ]
                .into_iter()
                .map(|(id, glyph, label, on, flip)| {
                    crate::widgets::toggle_button(
                        id,
                        glyph,
                        label,
                        on,
                        t,
                        cx.listener(move |this, _, _, cx| this.flip_filter_opt(flip, cx)),
                    )
                }),
            );
        let chosen = [self.narrow.0, self.narrow.1, self.narrow.2];
        // The kind, size and date choices are one button, whose menu has all three.
        let n = chosen.iter().filter(|&&at| at > 0).count();
        let label = if n == 0 {
            "Filters".to_string()
        } else {
            format!("Filters ({n})")
        };
        // With some chosen, a split button: the menu, without its chevron, and a part that
        // clears them.
        let main = div()
            .id("narrow-all")
            .named(gpui::Role::Button, label.clone())
            .reached()
            .px_2()
            .h_full()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .when(n > 0, |d| d.rounded_l(crate::theme::size::r6()))
            .when(n == 0, |d| d.rounded(crate::theme::size::r6()))
            .hover(|d| d.bg(t.hover))
            .child(label)
            .when(n == 0, |d| {
                d.child(crate::widgets::sized_icon(Icon::Down, 12., t.muted))
            })
            .tooltip(|_, cx| {
                crate::widgets::Tip::view("Kind of item, size and date modified".into(), cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.flip_narrow_menu(window, cx)));
        let clear = (n > 0).then(|| {
            div()
                .id("narrow-clear")
                .named(gpui::Role::Button, "Clear the filters")
                .reached()
                .px_1()
                .h_full()
                .flex()
                .flex_none()
                .items_center()
                .rounded_r(crate::theme::size::r6())
                .border_l_1()
                .border_color(t.accent)
                .hover(|d| d.bg(t.hover))
                .child(crate::widgets::sized_icon(Icon::Close, 12., t.muted))
                .tooltip(|_, cx| crate::widgets::Tip::view("Clear the filters".into(), cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.narrow_menu = None;
                    this.narrow = (0, 0, 0);
                    // As choosing Any for the last of them does: the search again, or the
                    // folder.
                    this.set_narrow(0, 0, cx);
                }))
        });
        let narrow = div()
            .h(px(22.))
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .rounded(crate::theme::size::r6())
            .border_1()
            .border_color(if n > 0 { t.accent } else { t.line_strong })
            .when(n > 0, |d| d.bg(t.selected))
            .text_xs()
            .child(main)
            .children(clear);
        Some(
            div()
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(t.line)
                .child(field_box)
                .when_some(self.bad_filter.clone(), |d, e| {
                    d.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(t.danger)
                            .child(format!("Not a pattern: {e}")),
                    )
                })
                .when_some(words, |d, w| {
                    d.child(div().text_xs().text_color(t.muted).child(w))
                })
                .child(narrow)
                .child(icon_button(
                    "replace-shown",
                    Icon::ReplaceAll,
                    "Rename the items shown (Replace with)",
                    !self.entries.is_empty() && self.found.is_none(),
                    t,
                    cx.listener(|this, _, window, cx| {
                        this.replace_names(&ReplaceNames, window, cx)
                    }),
                ))
                .child(icon_button(
                    "search-sub",
                    Icon::Search,
                    "Search the subfolders too (Enter)",
                    !self.filter_text.trim().is_empty() || self.narrow != (0, 0, 0),
                    t,
                    cx.listener(|this, _, _, cx| {
                        let q = this.filter_text.trim().to_string();
                        this.search(q, cx)
                    }),
                ))
                .child(icon_button(
                    "filter-close",
                    Icon::Close,
                    "Show the whole folder (Escape)",
                    true,
                    t,
                    cx.listener(|this, _, window, cx| {
                        this.close_filter(cx);
                        this.focus(window, cx);
                    }),
                )),
        )
    }

    /// Opens the menu of the kind, size and time choices at the pointer; closes it if it's open.
    fn flip_narrow_menu(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.narrow_menu = match self.narrow_menu {
            Some(_) => None,
            None => Some(window.mouse_position()),
        };
        cx.notify();
    }

    /// The words for the kind (0), size (1) or time (2) choices.
    fn narrow_names(which: usize) -> Vec<&'static str> {
        use ferry_core::files::find::{KINDS, SIZES, TIMES};
        match which {
            0 => KINDS.iter().map(|x| x.0).collect(),
            1 => SIZES.iter().map(|x| x.0).collect(),
            _ => TIMES.iter().map(|x| x.0).collect(),
        }
    }

    /// The menu of the kind, size and time choices side by side, from the filter line's Filters
    /// button, which stays open for more picks.
    pub(super) fn narrow_dropdown(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.narrow_menu?;
        let t = theme(cx);
        let chosen = [self.narrow.0, self.narrow.1, self.narrow.2];
        let me = cx.entity();
        let close = {
            let me = me.clone();
            move |_: &mut Window, cx: &mut App| {
                me.update(cx, |this, cx| {
                    this.narrow_menu = None;
                    cx.notify();
                })
            }
        };
        let column = |w: usize| {
            div()
                .flex()
                .flex_col()
                .min_w(px(150.))
                .child(
                    div()
                        .px_2()
                        .pt_1()
                        .pb_0p5()
                        .text_xs()
                        .text_color(t.muted)
                        .child(NARROW_TITLES[w]),
                )
                .children(
                    Self::narrow_names(w)
                        .into_iter()
                        .enumerate()
                        .map(|(i, label)| {
                            let me = me.clone();
                            crate::widgets::menu_item(
                                ("narrow-item", w * 100 + i),
                                if i == chosen[w] {
                                    Icon::Check
                                } else {
                                    Icon::Blank
                                },
                                label,
                                "",
                                true,
                                t,
                                move |_, _, cx| me.update(cx, |this, cx| this.set_narrow(w, i, cx)),
                            )
                        }),
                )
        };
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    crate::widgets::menu_box(t)
                        .flex_row()
                        .gap_1()
                        .children((0..3).map(column))
                        .id("narrow-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(move |_, window, cx| close(window, cx)),
                ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// Picks the kind, size or time (`which`) at index `to`.
    pub(super) fn set_narrow(&mut self, which: usize, to: usize, cx: &mut Context<Self>) {
        let at = match which {
            0 => &mut self.narrow.0,
            1 => &mut self.narrow.1,
            _ => &mut self.narrow.2,
        };
        *at = to;
        // A search shown is narrowed at once, then searched again with the choice, so what it
        // stopped short of isn't missed.
        let q = self.found.as_ref().map(|f| f.0.clone());
        if q.as_deref() == Some("") && self.narrow == (0, 0, 0) {
            // A search for a kind, size or date alone, with all of them back to Any: the folder.
            self.found = None;
            self.refilter();
        } else if let Some(q) = q {
            self.place_found();
            if !self.is_from_anywhere() {
                self.search(q, cx);
            }
        } else {
            self.refilter();
        }
        self.pick_none();
        self.cursor = None;
        cx.notify();
    }
}

/// What the kind (0), size (1) and time (2) choices are.
const NARROW_TITLES: [&str; 3] = ["Kind of item", "Size", "Date modified"];

/// How many of fsd's results a Search tab reads at a time.
const FSD_PAGE: u32 = 200;

/// A page of what fsd finds for `q` anywhere on the computer, from its `offset`th, and where the
/// next page starts.
#[cfg(feature = "fsd")]
fn fsd_find(q: &str, offset: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    let f = ferry_core::fsd::find(q, offset, FSD_PAGE)?;
    Ok((f.entries, f.next))
}

#[cfg(not(feature = "fsd"))]
fn fsd_find(_: &str, _: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    Err("This build can't search with Ferry Service: build it with --features fsd.".into())
}

/// The folder search from fsd's index, when the folder is on the computer and fsd has all of it
/// (`fsd::find_under`): `keep` decides, fsd's query only narrows what it sends. The items and
/// whether they're all; None to walk.
#[cfg(feature = "fsd")]
fn indexed(
    dev: &ferry_core::device::Device,
    dir: &str,
    q: &str,
    o: ferry_core::find::FindOpts,
    narrow: (usize, usize, usize),
    keep: &dyn Fn(&ferry_core::device::Entry) -> bool,
) -> Option<(Vec<ferry_core::device::Entry>, bool)> {
    if dev.kind() != "pc" || ferry_core::inside::is_inside(dir) {
        return None;
    }
    let text = ferry_core::files::find::fsd_text(q, o, narrow)?;
    let u = ferry_core::fsd::find_under(dir, &text, false, keep, SEARCH_MAX, SEARCH_TIME)?;
    Some((u.entries, u.complete))
}

#[cfg(not(feature = "fsd"))]
fn indexed(
    _: &ferry_core::device::Device,
    _: &str,
    _: &str,
    _: ferry_core::find::FindOpts,
    _: (usize, usize, usize),
    _: &dyn Fn(&ferry_core::device::Entry) -> bool,
) -> Option<(Vec<ferry_core::device::Entry>, bool)> {
    None
}
