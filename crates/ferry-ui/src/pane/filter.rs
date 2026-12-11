//! The filter line, searching the subfolders, kind, size and time, and fsd's results shown in a tab.

use super::*;

/// A folder with up to this many items is filtered at each key; a bigger one once typing pauses
/// for `FILTER_DELAY` ms.
const FILTER_AT_ONCE: usize = 2000;
const FILTER_DELAY: u64 = 180;
/// How long typing must pause before an Everything or fsd server's index is searched: each
/// search is a request to the server.
const SEARCH_DELAY: u64 = 500;

impl Pane {
    /// Shows what fsd found for `query` (anywhere on the computer) in place of the folder, once
    /// the folder being listed is in.
    pub fn show_found(
        &mut self,
        query: String,
        found: Vec<Entry>,
        complete: bool,
        cx: &mut Context<Self>,
    ) {
        if self.loading {
            self.pending_found = Some((query, found, complete));
        } else {
            self.put_found(query, found, complete);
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
                self.global = Some(q.clone());
                self.place(vec![]);
                self.searching = true;
                cx.spawn(async move |this, cx| {
                    let ask = q.clone();
                    let got = cx
                        .background_executor()
                        .spawn(async move {
                            // Run again just after a change made from the tab, fsd may not have
                            // seen it yet: what's gone isn't shown.
                            fsd_find(&ask, 0).map(|(mut found, next)| {
                                found.retain(|e| platform::native(&e.path).exists());
                                (found, next)
                            })
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.asked != asked {
                            return;
                        }
                        this.searching = false;
                        match got {
                            Ok((found, next)) => this.put_found(q, found, next.is_none()),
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
            Reopen::DbFile(path) if self.src == "pc" => {
                let name = basename(&path).to_string();
                self.open_file(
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

    pub(super) fn put_found(&mut self, query: String, found: Vec<Entry>, complete: bool) {
        let n = found.len();
        self.found = Some((query.clone(), complete));
        // Rows too, or the list would index past a shorter result.
        self.found_all = found;
        self.place_found();
        self.selected.clear();
        self.cursor = None;
        self.notice = Some(Notice::Done(format!(
            "{n} found on this computer for {query}{}.",
            if complete { "" } else { " (the first ones)" }
        )));
        self.global = Some(query);
    }

    /// Writes everything fsd finds for the search shown (not only the first ones listed) to an
    /// Everything file list (.efu), where the user picks.
    #[cfg(feature = "fsd")]
    pub(super) fn save_found(&mut self, cx: &mut Context<Self>) {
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
                        file.display()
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

    /// Shows what the search found, narrowed by the kind, size and time chosen.
    pub(super) fn place_found(&mut self) {
        let mut v = self.found_all.clone();
        folder::sort(&mut v, self.sort);
        if self.narrow != (0, 0, 0) {
            let now = chrono::Utc::now().timestamp();
            v.retain(|e| ferry_core::files::find::narrowed_to(e, self.narrow, now));
        }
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
        if self.tree_on() {
            let (es, depth) = folder::tree(&v, &self.kids);
            self.rows = (0..es.len()).map(Row::Item).collect();
            self.entries = es;
            self.depth = depth;
            self.folded_out = 0;
        } else {
            let rows = folder::group_rows(&mut v, self.group, chrono::Local::now());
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
            self.depth.clear();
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
        let chosen: Vec<String> = self.chosen().into_iter().map(|e| e.path).collect();
        let at = self
            .cursor
            .and_then(|i| self.entries.get(i))
            .map(|e| e.path.clone());
        // From what the search found, not the rows shown: in the tree those have the open
        // folders' items among them.
        if self.found.is_some() {
            self.place_found();
        } else {
            self.refilter();
        }
        let index: HashMap<&str, usize> = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.path.as_str(), i))
            .collect();
        self.selected = chosen
            .iter()
            .filter_map(|p| index.get(p.as_str()).copied())
            .collect();
        self.cursor = at
            .and_then(|p| index.get(p.as_str()).copied())
            .or_else(|| self.selected.iter().next().copied());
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
    /// it in place of what was picked in it.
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
                        folder::read_with(&dev, &path, hidden).map(|mut es| {
                            folder::sort(&mut es, sort);
                            es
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
                    Ok(es) => {
                        this.kids.insert(path, Some(es));
                    }
                    Err(e) => {
                        this.kids.remove(&path);
                        this.notice = Some(Notice::Error(e));
                    }
                }
                this.rearrange();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
            } else if self
                .entries
                .get(i + 1)
                .is_some_and(|n| dirname(&n.path) == at)
            {
                self.select_only(i + 1, cx);
                self.scroll_to(i + 1, ScrollStrategy::Bottom);
            }
        } else if !right {
            if let (true, Some(at)) = (open, at) {
                self.toggle_kids(at, cx);
            } else {
                let up = Some(dirname(&e.path));
                if let Some(j) = self.entries.iter().position(|x| folder::opens_as(x) == up) {
                    self.select_only(j, cx);
                    self.scroll_to(j, ScrollStrategy::Top);
                }
            }
        }
    }

    /// Opens the filter box, for the sidebar's Search all of an Everything or fsd server.
    pub fn open_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find(&Find, window, cx);
    }

    /// Opens the filter box (or goes back to it), as ⌘F does.
    pub(super) fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((f, _)) = &self.filter {
            window.focus(&f.focus_handle(cx));
            return;
        }
        let text = self.filter_text.clone();
        let field = cx.new(|cx| {
            let mut f = TextField::new(&text, 0..text.len(), cx);
            f.set_hint("Filter by name; Enter searches the subfolders too");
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
                    this.focus(window);
                }
            },
        );
        window.focus(&field.focus_handle(cx));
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
        if self.searching {
            self.asked += 1;
            self.searching = false;
        }
        let blank = self.filter_text.trim().is_empty();
        let indexed = matches!(self.dev.kind(), "everything" | "fsd") && self.global.is_none();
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
    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        self.found = None;
        self.refilter();
        self.selected.clear();
        self.cursor = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.show_preview(cx);
        cx.notify();
    }

    /// Takes the filter away: the whole folder shows again.
    pub(super) fn close_filter(&mut self, cx: &mut Context<Self>) {
        self.filter = None;
        self.narrow_menu = None;
        self.filter_text.clear();
        self.bad_filter = None;
        self.found = None;
        self.refilter();
        self.selected.clear();
        self.cursor = None;
        cx.notify();
    }

    /// Searches for `q` typed in the address box: as Enter in the filter box does, the box
    /// showing it.
    pub(super) fn search_typed(&mut self, q: String, cx: &mut Context<Self>) {
        self.filter_text = q.clone();
        if let Some((f, _)) = &self.filter {
            let f = f.clone();
            f.update(cx, |f, cx| f.set_text(&q, cx));
        }
        self.search(q, cx);
    }

    /// Searches the folder and its subfolders for names with `text` in them (* and ? match any run
    /// of characters and any one): an Everything server's own index when it has one, else by
    /// walking the folders (ferry-core's `files::find`).
    pub(super) fn search(&mut self, text: String, cx: &mut Context<Self>) {
        // With a kind, size or date chosen, no name is needed: everything of it is looked for.
        if text.is_empty() && self.narrow == (0, 0, 0) {
            return;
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
                            // The kind, size and date are taken while walking, so the first
                            // ones found all fit them as well as the name.
                            let now = chrono::Utc::now().timestamp();
                            let m = ferry_core::files::find::find_where(
                                &dev,
                                &dir,
                                |e| {
                                    query.fits(&e.name)
                                        && ferry_core::files::find::narrowed_to(e, narrow, now)
                                },
                                false,
                                SEARCH_MAX,
                                SEARCH_TIME,
                            );
                            Ok((m.entries, m.complete))
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.searching = false;
                match found {
                    Ok((mut entries, complete)) => {
                        folder::sort(&mut entries, this.sort);
                        this.found = Some((text, complete));
                        this.found_all = entries;
                        this.place_found();
                        this.selected.clear();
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
        if self.found.is_some() && self.global.is_none() {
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
            self.found.as_ref().map(|(q, complete)| {
                // What was found, not the open folders' items under it in the tree.
                let n = self.entries.len() - self.depth.iter().filter(|d| **d > 0).count();
                let what = if q.is_empty() {
                    String::new()
                } else {
                    format!(" for {q}")
                };
                format!(
                    "{n} found{what}{}",
                    if *complete {
                        ""
                    } else {
                        ", the first ones only"
                    }
                )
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
        // Narrow, the kind, size and date choices are one button, whose menu has all three.
        let room = self.filter_room.get();
        let together = room > 0. && room < NARROW_ROOM;
        let chip = |id: gpui::ElementId, label: SharedString, on: bool, tip: &'static str| {
            div()
                .id(id)
                .px_2()
                .h(px(22.))
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .rounded(crate::theme::size::r6())
                .border_1()
                .border_color(if on { t.accent } else { t.line_strong })
                .when(on, |d| d.bg(t.selected))
                .text_xs()
                .child(label)
                .child(crate::widgets::sized_icon(Icon::ChevDown, 12., t.muted))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
        };
        let chips: Vec<gpui::AnyElement> = if together {
            let n = chosen.iter().filter(|&&at| at > 0).count();
            let label = if n == 0 {
                "Filters".to_string()
            } else {
                format!("Filters ({n})")
            };
            vec![chip(
                "narrow-all".into(),
                label.into(),
                n > 0,
                "Kind of item, size and date modified",
            )
            .on_click(cx.listener(|this, _, window, cx| this.flip_narrow_menu(3, window, cx)))
            .into_any_element()]
        } else {
            (0..3usize)
                .map(|which| {
                    let at = chosen[which];
                    chip(
                        ("narrow", which).into(),
                        Self::narrow_names(which)[at].into(),
                        at > 0,
                        NARROW_TITLES[which],
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.flip_narrow_menu(which, window, cx)
                    }))
                    .into_any_element()
                })
                .collect()
        };
        let measured = self.filter_room.clone();
        let me = cx.entity().downgrade();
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
                // Drawn again when its width crosses `NARROW_ROOM`, with the choices apart or
                // together.
                .child(
                    gpui::canvas(
                        move |bounds, _, cx| {
                            let w = f32::from(bounds.size.width);
                            let old = measured.get();
                            if (w - old).abs() > 1. {
                                measured.set(w);
                                if old == 0. || (w < NARROW_ROOM) != (old < NARROW_ROOM) {
                                    let me = me.clone();
                                    cx.defer(move |cx| {
                                        let _ = me.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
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
                .children(chips)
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
                        this.focus(window);
                    }),
                )),
        )
    }

    /// Opens the menu of the kind (0), size (1) or time (2) choices, or of all three (3), at the
    /// pointer; closes it if it's open.
    fn flip_narrow_menu(&mut self, which: usize, window: &Window, cx: &mut Context<Self>) {
        self.narrow_menu = match self.narrow_menu {
            Some((w, _)) if w == which => None,
            _ => Some((which, window.mouse_position())),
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

    /// The menu of the kind, size or time choices, once its chip is clicked; or of all three side
    /// by side, from the one button a narrow filter line has, which stays open for more picks.
    pub(super) fn narrow_dropdown(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (which, at) = self.narrow_menu?;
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
        if which < 3 {
            return Some(
                crate::widgets::dropdown(
                    "narrow-menu",
                    at,
                    Self::narrow_names(which)
                        .into_iter()
                        .map(Into::into)
                        .collect(),
                    chosen[which],
                    t,
                    1,
                    move |i, _, cx| me.update(cx, |this, cx| this.set_narrow(which, i, cx)),
                    close,
                )
                .into_any_element(),
            );
        }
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
            if self.global.is_none() {
                self.search(q, cx);
            }
        } else {
            self.refilter();
        }
        self.selected.clear();
        self.cursor = None;
        cx.notify();
    }
}

/// Under this width the filter line's kind, size and date choices are one button.
const NARROW_ROOM: f32 = 600.;

/// What the kind (0), size (1) and time (2) choices are.
const NARROW_TITLES: [&str; 3] = ["Kind of item", "Size", "Date modified"];

/// A page of what fsd finds for `q` anywhere on the computer, from its `offset`th, and where the
/// next page starts.
#[cfg(feature = "fsd")]
fn fsd_find(q: &str, offset: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    let f = ferry_core::fsd::find(q, offset, 200)?;
    Ok((f.entries, f.next))
}

#[cfg(not(feature = "fsd"))]
fn fsd_find(_: &str, _: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    Err("This build can't search with Ferry Service: build it with --features fsd.".into())
}
