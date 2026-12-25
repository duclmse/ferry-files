//! Listing the folder: the background read, the search and the thumbnails that follow.

use super::*;

impl Pane {
    /// Lists the folder again, away from the UI thread.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        // A Search tab listed again in place (List again, or after a change made from it): its
        // search is run again, rather than the folder under it shown in the results' place.
        // Going to a folder has ended the search first (`switch`).
        if let Some(s) = self.search_shown() {
            self.reopen_now(s, cx);
            return;
        }
        cx.emit(PaneEvent::Moved);
        // Gone to another folder: the marks were for the one before.
        if self.cmp.as_ref().is_some_and(|c| c.0 != self.path) {
            self.cmp = None;
            self.diff_only = false;
            cx.emit(PaneEvent::CompareStop);
        }
        self.asked += 1;
        self.stale = false;
        let asked = self.asked;
        let (dev, path) = (self.dev.clone(), self.path.clone());
        let columns = self.view == View::Columns;
        self.col_root = next_root(self.col_root.take(), &self.src, &path);
        let root = self.col_root.as_ref().map(|r| r.1.clone());
        let hidden = self.hidden;
        let sort = self.sort;
        // In columns, gone up from a folder (←, Back, a column to the left): the folder on the
        // way back down is picked, as it's still shown.
        if columns && self.pending_select.is_none() && self.listed_of.0 == self.src {
            self.pending_select = on_the_way(&self.path, &self.listed_of.1);
        }
        // The folders still on the way keep their listing, unless refreshed or listed otherwise.
        let keep: Vec<(String, Arc<Vec<Entry>>)> =
            if columns && !self.columns_stale && self.columns_how == (hidden, sort) {
                self.columns.clone()
            } else {
                vec![]
            };
        // The picked folder's column is listed again once the selection is back.
        if self.columns_stale {
            self.drop_next_col();
        }
        self.columns_stale = false;
        self.columns_how = (hidden, sort);
        // Gone to another folder: the tree's open folders were in the one before. Here still,
        // they're listed again with it.
        if self.kids_of != self.path {
            self.kids.clear();
            self.kids_of = self.path.clone();
            self.clear_thumbs();
        }
        let open: Vec<String> = self.kids.keys().cloned().collect();
        self.relist_tree(cx);
        self.read_git(cx);
        self.want_space(cx);
        self.loading = true;
        self.loading_more = false;
        // A search it overtakes won't clear its flag.
        self.searching = false;
        // A change followed here (fsd, another pane) lists the same folder again: an open menu
        // stays, or it would vanish while being used in a folder that keeps changing.
        if self.listed_of != (self.src.clone(), self.path.clone()) {
            self.menu = None;
            self.col_menu = None;
        }
        cx.notify();
        let on_pc = self.src == "pc";
        cx.spawn(async move |this, cx| {
            let (read, left, kids, offline) = cx
                .background_executor()
                .spawn(async move {
                    // The column view also lists the folders this one is in, up to the top.
                    let mut left = vec![];
                    if columns {
                        let mut at = path.clone();
                        while at != "/" && Some(&at) != root.as_ref() && left.len() < COLUMNS {
                            let up = dirname(&at);
                            // Reached the top, or a path whose parent is itself.
                            if up == at {
                                break;
                            }
                            at = up;
                            let es = match keep.iter().find(|(d, _)| *d == at) {
                                Some((_, es)) => es.clone(),
                                None => {
                                    let mut es =
                                        folder::read_with(&dev, &at, hidden).unwrap_or_default();
                                    folder::sort(&mut es, sort);
                                    Arc::new(es)
                                }
                            };
                            left.push((at.clone(), es));
                        }
                        left.reverse();
                    }
                    let kids: Vec<(String, Option<Vec<Entry>>)> = open
                        .into_iter()
                        .map(|k| {
                            let es = folder::read_with(&dev, &k, hidden).ok().map(|mut es| {
                                folder::sort(&mut es, sort);
                                es
                            });
                            (k, es)
                        })
                        .collect();
                    // Sorted here, not on the UI thread: 100,000 names take a while.
                    let page =
                        folder::read_page(&dev, &path, hidden, 0, PAGE, sort).map(|mut p| {
                            folder::sort(&mut p.entries, sort);
                            p
                        });
                    // A folder of a disk that isn't connected: what fsd's index kept of it.
                    let offline = match &page {
                        Err(_) if on_pc => crate::offline::folder(&path).map(|(disk, mut es)| {
                            es.retain(|e| hidden || !e.is_hidden());
                            folder::sort(&mut es, sort);
                            (disk, es)
                        }),
                        _ => None,
                    };
                    (page, left, kids, offline)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.set_columns(left);
                this.loading = false;
                this.thumbs_hold = false;
                // An open folder that can't be read now (gone) closes.
                for (k, es) in kids {
                    match es {
                        Some(es) if this.kids.contains_key(&k) => {
                            this.kids.insert(k, Some(es));
                        }
                        Some(_) => {}
                        None => folder::close_kids(&mut this.kids, &k),
                    }
                }
                let pending = this.pending_select.is_some();
                // A folder to pick that's joined in the tree with the one folder in it is closed,
                // so it's the one picked, and what's to be done is done to it.
                if let Some(p) = &this.pending_select
                    && let Some(Some(es)) = this.kids.get(p)
                    && folder::only(es).is_some()
                {
                    folder::close_kids(&mut this.kids, p);
                }
                let also = std::mem::take(&mut this.pending_also);
                // Asked for this folder, not one since left.
                let arrive = this.arrive.take().filter(|a| a.0 == this.path).map(|a| a.1);
                let arrive_at = this.arrive_at.take().filter(|a| a.0 == this.path);
                let picked = match this.pending_select.take() {
                    // The arrows go on from the folder come from, though it isn't picked.
                    Some(p) if arrive == Some(Arrive::Nothing) => Picked {
                        chosen: Default::default(),
                        cursor: Some(p),
                        anchor: None,
                        joined: None,
                    },
                    Some(p) => {
                        this.act_now = this.pending_act.take();
                        // The last of a range is the one clicked.
                        Picked {
                            cursor: also.last().or(Some(&p)).cloned(),
                            anchor: Some(p.clone()),
                            chosen: std::iter::once(p).chain(also).collect(),
                            joined: None,
                        }
                    }
                    None => {
                        if matches!(this.pending_act, Some(FolderAct::FolderMenu(_))) {
                            this.act_now = this.pending_act.take();
                        }
                        this.picked()
                    }
                };
                let listed_of = (this.src.clone(), this.path.clone());
                let same_folder = this.listed_of == listed_of;
                let fell_back = this.fallback.take();
                let was_offline = this.offline.take();
                this.offline = offline.as_ref().map(|(disk, _)| disk.clone());
                match read {
                    Ok(page) => {
                        let mut entries = page.entries;
                        (this.got, this.total) = (page.read, page.total);
                        // The sort was changed while it was read: sorted again, as it's rare.
                        if this.sort != sort {
                            folder::sort(&mut entries, this.sort);
                        }
                        this.all = entries;
                        this.code_rows = None;
                        this.found = None;
                        this.global = None;
                        this.listed = None;
                        this.refilter();
                        if let Some((q, found, next, took)) = this.pending_found.take() {
                            this.put_found(q, found, next, took);
                        }
                        if let Some(r) = this.reopen.take() {
                            this.reopen_now(r, cx);
                        }
                        if matches!(this.notice, Some(Notice::Error(_))) {
                            this.notice = None;
                        }
                    }
                    // The folder last shown there has gone: its home folder instead.
                    Err(_) if fell_back.is_some() => {
                        this.path = fell_back.unwrap_or_default();
                        this.load(cx);
                        return;
                    }
                    Err(_) if offline.is_some() => {
                        let entries = offline.map(|(_, es)| es).unwrap_or_default();
                        (this.got, this.total) = (entries.len() as u64, entries.len() as u64);
                        this.all = entries;
                        this.code_rows = None;
                        this.found = None;
                        this.global = None;
                        this.listed = None;
                        this.refilter();
                        // Said once on the way in, not at every folder of the disk.
                        if was_offline.is_none() {
                            let disk = this.offline.clone().unwrap_or_default();
                            this.notice = Some(Notice::Done(crate::offline::notice(&disk)));
                        }
                    }
                    Err(e) => {
                        (this.got, this.total) = (0, 0);
                        this.all.clear();
                        this.code_rows = None;
                        this.entries.clear();
                        this.notice = Some(Notice::Error(e));
                    }
                }
                // What was selected stays selected, where it still is.
                this.pick_again(picked);
                if arrive == Some(Arrive::First)
                    && this.selected.is_empty()
                    && !this.entries.is_empty()
                {
                    this.selected = BTreeSet::from([0]);
                    (this.cursor, this.anchor) = (Some(0), Some(0));
                }
                // A menu on what was picked closes once that's gone.
                if this.menu.is_some_and(|m| m.1) && this.selected.is_empty() {
                    this.menu = None;
                }
                // Listed again with nothing picked, the same folder (a change followed, or a
                // refresh): the list stays where it is. Another folder starts at the top.
                match this.cursor.filter(|_| !this.selected.is_empty()) {
                    Some(i) if !same_folder || pending => this.scroll_to(i, ScrollStrategy::Center),
                    Some(_) => {}
                    None if !same_folder => this.scroll.scroll_to_item(0, ScrollStrategy::Top),
                    None => {}
                }
                if let Some((_, at)) = arrive_at {
                    this.scroll_as_column(at);
                }
                this.listed_of = listed_of;
                this.read_tags(cx);
                this.show_preview(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Pane {
    /// Scrolls the folder shown to `at`, where it was as a column to the left. Not when an item is
    /// picked that this would leave out of view, as with groups that were closed in that column.
    fn scroll_as_column(&mut self, at: Point<Pixels>) {
        let mut s = self.scroll.0.borrow_mut();
        let row = self
            .cursor
            .filter(|_| !self.selected.is_empty())
            .and_then(|i| self.rows.iter().position(|r| *r == Row::Item(i)));
        if let Some(r) = row {
            let top = r as f32 * row_h() + f32::from(at.y);
            let room = f32::from(s.base_handle.bounds().size.height);
            if top < -row_h() || top > room {
                return;
            }
        }
        // In place of the scrolling asked for just before.
        s.deferred_scroll_to_item = None;
        s.base_handle.set_offset(at);
    }

    /// The columns to the left as listed, each scrolled to the folder on the way, and the strip
    /// to its right end, where the folder shown is.
    fn set_columns(&mut self, left: Vec<(String, Arc<Vec<Entry>>)>) {
        self.columns = left;
        self.group_columns();
        self.col_scrolls
            .resize_with(self.columns.len(), UniformListScrollHandle::new);
        for (c, (_, es)) in self.columns.iter().enumerate() {
            let next = match self.columns.get(c + 1) {
                Some((d, _)) => d,
                None => &self.path,
            };
            // Its row, past the headings before it.
            let row = es.iter().position(|e| e.path == *next).and_then(|i| {
                self.col_rows[c]
                    .iter()
                    .position(|r| matches!(r, Row::Item(j) if *j == i))
            });
            if let Some(r) = row {
                self.col_scrolls[c].scroll_to_item(r, ScrollStrategy::Center);
            }
        }
        if self.view == View::Columns {
            self.col_strip.scroll_to_item(self.columns.len());
        }
        // Gone to another folder: the folders' widths dragged to stay, not the ZIP's.
        self.col_ws.retain(|k, _| !k.starts_with("zip:"));
    }
}

impl Pane {
    /// The columns to the left and the picked folder's grouped as the folder shown is.
    pub(super) fn group_columns(&mut self) {
        let now = chrono::Local::now();
        let g = self.group;
        // `on` is the folder of `dir` the next column lists, kept in sight when its group is
        // closed, so the way down stays shown.
        let rows = |dir: &str, es: &[Entry], on: Option<&str>| {
            let rows = folder::group_order(es, g, now);
            let keep = on.and_then(|p| es.iter().position(|e| e.path == p));
            Rc::new(match self.col_folded.get(dir) {
                Some(shut) if !shut.is_empty() => folded_rows(rows, shut, keep),
                _ => rows,
            })
        };
        let path = self.path.as_str();
        self.col_rows = self
            .columns
            .iter()
            .enumerate()
            .map(|(c, (d, es))| {
                let on = self
                    .columns
                    .get(c + 1)
                    .map_or(path, |(next, _)| next.as_str());
                rows(d, es, Some(on))
            })
            .collect();
        self.next_rows = match &self.next_col {
            Some((d, Some(Ok(es)))) => rows(d, es, None),
            _ => Rc::default(),
        };
    }

    /// Opens or closes the group `name` in the column of folder `dir` (not the shown one's),
    /// or with `all` every group there.
    pub(super) fn toggle_col_group(
        &mut self,
        dir: String,
        name: String,
        all: bool,
        cx: &mut Context<Self>,
    ) {
        let es = self
            .columns
            .iter()
            .find(|(d, _)| *d == dir)
            .map(|(_, es)| es.clone())
            .or_else(|| match &self.next_col {
                Some((d, Some(Ok(es)))) if *d == dir => Some(es.clone()),
                _ => None,
            });
        let heads: Vec<String> = es
            .map(|es| {
                folder::group_order(&es, self.group, chrono::Local::now())
                    .into_iter()
                    .filter_map(|r| match r {
                        Row::Head(h, _) => Some(h),
                        Row::Item(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let shut = self.col_folded.entry(dir).or_default();
        let close = !shut.contains(&name);
        match (all, close) {
            (true, true) => *shut = heads.into_iter().collect(),
            (true, false) => shut.clear(),
            (false, true) => {
                shut.insert(name);
            }
            (false, false) => {
                shut.remove(&name);
            }
        }
        self.group_columns();
        cx.notify();
    }
}

/// `rows` (from `folder::group_order`) without the items of the groups in `shut`, but item
/// `keep` (the folder on the way down) stays under its closed heading; the headings stay, to
/// open them again with.
fn folded_rows(
    rows: Vec<Row>,
    shut: &std::collections::HashSet<String>,
    keep: Option<usize>,
) -> Vec<Row> {
    let mut out = Vec::with_capacity(rows.len());
    let mut closed = false;
    for r in rows {
        match &r {
            Row::Head(h, _) => {
                closed = shut.contains(h);
                out.push(r);
            }
            Row::Item(i) if closed && Some(*i) != keep => {}
            Row::Item(_) => out.push(r),
        }
    }
    out
}

/// The column view's first folder, (device, folder), once `path` on `src` is shown: kept while
/// the folder shown is in it, moved up to it when gone above, dropped on another device.
pub(super) fn next_root(
    root: Option<(String, String)>,
    src: &str,
    path: &str,
) -> Option<(String, String)> {
    match root {
        Some((s, r)) if s == src => {
            if r == path || crate::app::inside(&r, path) {
                Some((s, r))
            } else {
                Some((s, path.to_string()))
            }
        }
        _ => None,
    }
}

/// The folder in `dir` on the way down to `from`, when `from` is inside it.
pub(super) fn on_the_way(dir: &str, from: &str) -> Option<String> {
    let base = if dir.ends_with('/') {
        dir.to_string()
    } else {
        format!("{dir}/")
    };
    let rest = from.strip_prefix(&base)?;
    let first = rest.split('/').next().filter(|f| !f.is_empty())?;
    Some(format!("{base}{first}"))
}

#[cfg(test)]
mod folding_tests {
    use super::*;

    #[test]
    fn a_closed_group_keeps_its_heading() {
        let rows = vec![
            Row::Head("A".into(), 2),
            Row::Item(3),
            Row::Item(0),
            Row::Head("B".into(), 1),
            Row::Item(1),
        ];
        let shut = std::collections::HashSet::from(["A".to_string()]);
        assert_eq!(
            folded_rows(rows.clone(), &shut, None),
            [
                Row::Head("A".into(), 2),
                Row::Head("B".into(), 1),
                Row::Item(1)
            ]
        );
        // The folder on the way down stays under its closed heading.
        assert_eq!(
            folded_rows(rows, &shut, Some(0)),
            [
                Row::Head("A".into(), 2),
                Row::Item(0),
                Row::Head("B".into(), 1),
                Row::Item(1)
            ]
        );
    }
}
