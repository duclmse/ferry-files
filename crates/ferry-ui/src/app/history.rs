//! Undo (⌘Z); Settings > History lists what can be undone.

use super::*;

impl Ferry {
    /// ⌘Z: takes back the newest action that can be, saying how it went in the active pane.
    pub(super) fn undo_last(&mut self, _: &UndoLast, _: &mut Window, cx: &mut Context<Self>) {
        match self.undos.len() {
            0 => {
                let pane = self.active_pane();
                pane.update(cx, |p, cx| p.tell("Nothing to undo.".into(), false, cx));
            }
            n => self.undo_at(n - 1, cx),
        }
    }

    /// Takes back action `i` of those that can be.
    pub(super) fn undo_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let pane = self.active_pane();
        if i >= self.undos.len() {
            return;
        }
        let (what, u) = self.undos.remove(i);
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
                    Ok(m) => {
                        this.favs_follow(&u, true, cx);
                        (m, false)
                    }
                    Err(e) => (format!("Couldn't undo “{what}”: {e}"), true),
                };
                pane.update(cx, |p, cx| p.tell(words, bad, cx));
                for (src, dir) in u.folders() {
                    for p in this.every() {
                        let (src, dir) = (src.clone(), dir.clone());
                        p.update(cx, |p, cx| {
                            if p.src == src && p.path == dir {
                                p.load(cx);
                            }
                        });
                    }
                }
            });
        })
        .detach();
    }
}
