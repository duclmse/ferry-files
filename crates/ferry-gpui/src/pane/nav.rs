//! Going around: back, forward, up, opening, and selecting with the mouse and keys.

use super::*;

impl Pane {
    pub(super) fn back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((src, path)) = self.back.pop() {
            let was = (self.src.clone(), self.path.clone());
            if self.switch(&src, path, cx) {
                self.forward.push(was);
            }
        }
    }

    pub(super) fn forward(&mut self, _: &Forward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((src, path)) = self.forward.pop() {
            let was = (self.src.clone(), self.path.clone());
            if self.switch(&src, path, cx) {
                self.back.push(was);
            }
        }
    }

    pub(super) fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.path != "/" {
            let src = self.src.clone();
            self.go(&src, dirname(&self.path), cx);
        }
    }

    pub(super) fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.load(cx);
    }

    pub(super) fn open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.cursor {
            self.open_entry(i, cx);
        }
    }

    /// Whether a file of this name opens in the editor rather than its own app.
    pub(super) fn edits_as_text(name: &str) -> bool {
        let x = name
            .rsplit_once('.')
            .map(|(_, x)| x.to_lowercase())
            .unwrap_or_default();
        TEXT_EXTS.contains(&x.as_str())
    }

    /// Opens a folder here; a file in the computer's app for it (a phone's file: a copy of it, as
    /// the Tauri app does, so changes don't go back to the phone).
    pub(super) fn open_entry(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(e) = self.entries.get(i).cloned() else {
            return;
        };
        if e.dir {
            let src = self.src.clone();
            self.go(&src, e.path, cx);
            return;
        }
        if Self::edits_as_text(&e.name) && e.size <= crate::editor::TEXT_MAX {
            self.open_editor(e.path, cx);
            return;
        }
        if crate::db::opens(&e.name) {
            let (dev, mac) = (self.dev.clone(), self.src == "mac");
            let v = cx.new(|cx| crate::db::DbView::new(dev, e.path.clone(), mac, cx));
            let sub = cx.subscribe(&v, |this, _, _: &crate::db::DbEvent, cx| {
                this.dbv = None;
                this.focus_next = true;
                cx.notify();
            });
            self.dbv = Some((v, sub));
            cx.notify();
            return;
        }
        if e.name.to_lowercase().ends_with(".epub") {
            self.open_book(e.path, cx);
            return;
        }
        if crate::player::plays(&e.name) && ferry_core::preview::ffmpeg::tools().is_some() {
            let (dev, mac) = (self.dev.clone(), self.src == "mac");
            let v = cx.new(|cx| {
                crate::player::PlayerView::new(dev, e.path.clone(), e.size, mac, e.name.clone(), cx)
            });
            let sub = cx.subscribe(&v, |this, _, _: &crate::player::PlayerEvent, cx| {
                this.player = None;
                this.focus_next = true;
                cx.notify();
            });
            self.player = Some((v, sub));
            cx.notify();
            return;
        }
        let (dev, mac) = (self.dev.clone(), self.src == "mac");
        self.work(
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
        let pics: Vec<bool> = self
            .entries
            .iter()
            .map(|e| !e.dir && crate::preview::is_picture(&e.name))
            .collect();
        if let Some(i) = next_picture(&pics, self.cursor, by) {
            self.select_only(i, cx);
            self.scroll_to(i, ScrollStrategy::Center);
        }
    }

    /// ← and →: in the list, with a picture in the preview, the picture before or after it; in
    /// thumbnails, the tile before or after; in columns, up a folder or into the one picked.
    pub(super) fn arrow(&mut self, by: isize, cx: &mut Context<Self>) {
        match self.view {
            View::List if self.preview_on && self.preview.read(cx).showing_picture() => {
                self.step_picture(by, cx)
            }
            View::Thumbs => self.step(by, false, cx),
            View::Columns if by < 0 => {
                if self.path != "/" {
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
                        let (src, path) = (self.src.clone(), e.path.clone());
                        self.go(&src, path, cx);
                    }
                    None => cx.propagate(),
                }
            }
            _ => cx.propagate(),
        }
    }

    /// Brings item `i` into view: in thumbnails, its row.
    pub(super) fn scroll_to(&self, i: usize, how: ScrollStrategy) {
        let item = if self.view == View::Thumbs {
            i / self.per_row()
        } else {
            i
        };
        self.scroll.scroll_to_item(item, how);
    }

    pub(super) fn select_only(&mut self, i: usize, cx: &mut Context<Self>) {
        self.selected = BTreeSet::from([i]);
        self.cursor = Some(i);
        self.show_preview(cx);
        cx.notify();
    }

    /// Moves the cursor `by` items (a row of tiles for ↑ ↓ in thumbnails), picking it, or with
    /// `extend` adding it to what's picked.
    fn step(&mut self, by: isize, extend: bool, cx: &mut Context<Self>) {
        let Some(i) = stepped(self.cursor, by, self.entries.len()) else {
            return;
        };
        if extend {
            self.selected.insert(i);
            self.cursor = Some(i);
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

    /// ↑ and ↓: an item, or in thumbnails a row of them.
    fn line(&self) -> isize {
        if self.view == View::Thumbs {
            self.per_row() as isize
        } else {
            1
        }
    }

    pub(super) fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(self.line(), false, cx);
    }

    pub(super) fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-self.line(), false, cx);
    }

    pub(super) fn extend_next(&mut self, _: &ExtendNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(self.line(), true, cx);
    }

    pub(super) fn extend_prev(&mut self, _: &ExtendPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-self.line(), true, cx);
    }

    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = (0..self.entries.len()).collect();
        self.show_preview(cx);
        cx.notify();
    }

    /// A click on row `i`: selects it, adds or takes it away (⌘ or Ctrl), or selects up to it
    /// (shift); a double click opens it.
    pub(super) fn click_row(&mut self, i: usize, ev: &ClickEvent, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Activated);
        let m = ev.modifiers();
        if ev.click_count() >= 2 {
            self.open_entry(i, cx);
            return;
        }
        if m.shift {
            let from = self.cursor.unwrap_or(i);
            let (a, b) = (from.min(i), from.max(i));
            self.selected = (a..=b).collect();
        } else if m.secondary() {
            if !self.selected.remove(&i) {
                self.selected.insert(i);
            }
            self.cursor = Some(i);
        } else {
            self.selected = BTreeSet::from([i]);
            self.cursor = Some(i);
        }
        self.show_preview(cx);
        cx.notify();
    }

    pub(super) fn sort_by(&mut self, key: SortKey, cx: &mut Context<Self>) {
        self.set_sort(self.sort.clicked(key), cx);
    }

    /// Sorts the list by `sort`, keeping the same files picked.
    pub(super) fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        let chosen: Vec<String> = self.chosen().into_iter().map(|e| e.path).collect();
        self.sort = sort;
        folder::sort(&mut self.all, self.sort);
        folder::sort(&mut self.entries, self.sort);
        self.selected = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| chosen.contains(&e.path))
            .map(|(i, _)| i)
            .collect();
        self.cursor = self.selected.iter().next().copied();
        cx.notify();
    }
}
