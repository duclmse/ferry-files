//! Undo (⌘Z) and Redo (⇧⌘Z); Settings > History lists what can be undone and done again.

use super::*;

impl Ferry {
    /// An action that can be taken back was done. Whatever adds one comes through here: what was
    /// undone before it can't be done again.
    pub(super) fn did(&mut self, what: String, u: Undo) {
        self.undos.push((what, u));
        self.redos.clear();
        self.acts += 1;
    }

    /// What Settings > History lists.
    pub(super) fn past(&self) -> crate::settings::Past {
        (
            self.undos.iter().map(|(w, _)| w.clone()).collect(),
            self.redos.iter().map(|(w, _)| w.clone()).collect(),
        )
    }

    /// ⌘Z: takes back the newest action that can be, saying how it went in the active pane.
    pub(super) fn undo_last(&mut self, _: &UndoLast, _: &mut Window, cx: &mut Context<Self>) {
        match self.undos.len() {
            0 => self.nothing_to("undo", cx),
            n => self.undo_at(n - 1, cx),
        }
    }

    /// ⇧⌘Z: does again what was undone last.
    pub(super) fn redo_last(&mut self, _: &RedoLast, _: &mut Window, cx: &mut Context<Self>) {
        match self.redos.len() {
            0 => self.nothing_to("redo", cx),
            n => self.redo_at(n - 1, cx),
        }
    }

    fn nothing_to(&self, what: &str, cx: &mut Context<Self>) {
        self.active_pane()
            .update(cx, |p, cx| p.tell(format!("Nothing to {what}."), false, cx));
    }

    /// Takes back action `i` of those that can be.
    pub(super) fn undo_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let pane = self.active_pane();
        if i >= self.undos.len() {
            return;
        }
        let (what, u) = self.undos.remove(i);
        let acts = self.acts;
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let u2 = u.clone();
            let done = cx
                .background_executor()
                .spawn(async move { undo::run(&st, &u2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (words, bad) = match done {
                    Ok((m, redo)) => {
                        this.favs_follow(&u, true, cx);
                        if let Some(r) = redo.filter(|_| this.acts == acts) {
                            this.redos.push((what, r));
                        }
                        (m, false)
                    }
                    Err(e) => (format!("Couldn't undo “{what}”: {e}"), true),
                };
                pane.update(cx, |p, cx| p.tell(words, bad, cx));
                this.show_changed(&u, cx);
            });
        })
        .detach();
    }

    /// Does action `i` of those undone again.
    pub(super) fn redo_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let pane = self.active_pane();
        if i >= self.redos.len() {
            return;
        }
        let (what, r) = self.redos.remove(i);
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let (u, said) = cx
                .background_executor()
                .spawn(async move { undo::redo(&st, &r) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (words, bad) = match said {
                    Ok(m) => (m, false),
                    Err(e) => (format!("Couldn't redo “{what}”: {e}"), true),
                };
                pane.update(cx, |p, cx| p.tell(words, bad, cx));
                // Also when it stopped part way: that much can be undone.
                if let Some(u) = u {
                    this.favs_follow(&u, false, cx);
                    this.show_changed(&u, cx);
                    this.undos.push((what, u));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Lists again the folders `u` changed, where they're shown.
    fn show_changed(&self, u: &Undo, cx: &mut Context<Self>) {
        let dirs = u.folders();
        for p in self.every() {
            p.update(cx, |p, cx| {
                if dirs.iter().any(|(src, dir)| p.lists(src, dir)) {
                    p.load(cx);
                }
            });
        }
        cx.notify();
    }
}
