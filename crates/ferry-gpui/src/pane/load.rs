//! Listing the folder: the background read, the search and the thumbnails that follow.

use super::*;

impl Pane {
    /// Lists the folder again, away from the UI thread.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Moved);
        // Gone to another folder: the marks were for the one before.
        if self.cmp.as_ref().is_some_and(|c| c.0 != self.path) {
            self.cmp = None;
            self.diff_only = false;
            cx.emit(PaneEvent::CompareStop);
        }
        self.asked += 1;
        let asked = self.asked;
        let (dev, path) = (self.dev.clone(), self.path.clone());
        let columns = self.view == View::Columns;
        let hidden = self.hidden;
        let sort = self.sort;
        // Gone to another folder: the tree's open folders were in the one before. Here still,
        // they're listed again with it.
        if self.kids_of != self.path {
            self.kids.clear();
            self.kids_of = self.path.clone();
            self.thumbs.clear();
        }
        let open: Vec<String> = self.kids.keys().cloned().collect();
        self.relist_tree(cx);
        self.want_space(cx);
        self.loading = true;
        self.loading_more = false;
        // A search it overtakes won't clear its flag.
        self.searching = false;
        self.menu = None;
        self.col_menu = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (read, left, kids) = cx
                .background_executor()
                .spawn(async move {
                    // The column view also lists the folders this one is in, up to COLUMNS.
                    let mut left = vec![];
                    if columns {
                        let mut at = path.clone();
                        while at != "/" && left.len() < COLUMNS {
                            at = dirname(&at);
                            let mut es = folder::read(&dev, &at).unwrap_or_default();
                            folder::sort(&mut es, Sort::default());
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
                    (
                        folder::read_page(&dev, &path, hidden, 0, PAGE, sort),
                        left,
                        kids,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.columns = left;
                this.loading = false;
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
                let chosen: Vec<String> = match this.pending_select.take() {
                    Some(p) => {
                        this.act_now = this.pending_act.take();
                        vec![p]
                    }
                    None => this.chosen().into_iter().map(|e| e.path).collect(),
                };
                let fell_back = this.fallback.take();
                match read {
                    Ok(page) => {
                        let mut entries = page.entries;
                        (this.got, this.total) = (page.read, page.total);
                        folder::sort(&mut entries, this.sort);
                        this.all = entries;
                        this.code_rows = None;
                        this.found = None;
                        this.global = None;
                        this.refilter();
                        if let Some((q, found, complete)) = this.pending_found.take() {
                            this.put_found(q, found, complete);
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
                    Err(e) => {
                        (this.got, this.total) = (0, 0);
                        this.all.clear();
                        this.code_rows = None;
                        this.entries.clear();
                        this.notice = Some(Notice::Error(e));
                    }
                }
                // What was selected stays selected, where it still is.
                this.selected = this
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| chosen.contains(&e.path))
                    .map(|(i, _)| i)
                    .collect();
                this.cursor = this.selected.iter().next().copied();
                match this.cursor {
                    Some(i) => this.scroll_to(i, ScrollStrategy::Center),
                    None => this.scroll.scroll_to_item(0, ScrollStrategy::Top),
                }
                this.show_preview(cx);
                cx.notify();
            });
        })
        .detach();
    }
}
