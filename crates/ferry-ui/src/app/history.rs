//! Undo (⌘Z) and Redo (⇧⌘Z); Settings > History lists what can be undone and done again.

use super::*;
use crate::file_editor::FileEditor;
use crate::find_in::count;
use gpui::WeakEntity;
use std::rc::Rc;

/// An action that can be undone, or done again.
pub(super) struct Step<T> {
    pub what: String,
    /// What's on a device; None when only tabs were changed.
    pub act: Option<T>,
    /// The texts changed in tabs with changes not saved (Replace in folder).
    pub tabs: Vec<InTab>,
    /// What an earlier try left. ⌘Z goes on to the action before it, or one file edited since
    /// would hold up all the others; Settings > History offers it.
    pub tried: bool,
}

/// A tab's text changed with its file left as it is, and what turns that round.
#[derive(Clone)]
pub(super) struct InTab {
    pub file: WeakEntity<FileEditor>,
    /// As it is while nothing else changed it, and as it's to be again.
    pub now: Rc<str>,
    pub other: Rc<str>,
}

/// Puts the other text in each of `tabs`. One edited since is left as it is. What was changed,
/// what wasn't and can be tried again, and why.
fn swap_tabs(tabs: Vec<InTab>, cx: &mut App) -> (Vec<InTab>, Vec<InTab>, Vec<String>) {
    let (mut done, mut left, mut why) = (vec![], vec![], vec![]);
    for tab in tabs {
        let Some(file) = tab.file.upgrade() else {
            why.push("A tab with changes not saved is closed.".to_string());
            continue;
        };
        let e = file.read(cx);
        let text = e.text.clone();
        let name = ferry_core::device::basename(e.path()).to_string();
        let is = text.read(cx).saved_text();
        if is == *tab.other {
            continue;
        }
        if e.busy() {
            why.push(format!("{name} is being saved or read in its tab."));
            left.push(tab);
        } else if is != *tab.now {
            why.push(format!("{name} was edited since in its tab."));
            left.push(tab);
        } else {
            text.update(cx, |e, cx| e.put_text(tab.other.to_string(), cx));
            done.push(InTab {
                file: tab.file,
                now: tab.other,
                other: tab.now,
            });
        }
    }
    (done, left, why)
}

/// What's said of an undo (or a redo): of the devices, `act`, and of the tabs.
fn said(
    act: Option<Result<String, String>>,
    in_tabs: Option<String>,
    why: Vec<String>,
    tried: bool,
) -> Result<String, String> {
    let mut bad = !why.is_empty();
    let mut words = vec![];
    match act {
        Some(Ok(m)) => words.push(m),
        Some(Err(e)) => {
            bad = true;
            words.push(e);
        }
        None => {}
    }
    words.extend(in_tabs);
    words.extend(why);
    if tried {
        words.push("Settings > History can try what's left again.".into());
    }
    if words.is_empty() {
        words.push("The text was that already.".into());
    }
    let words = words.join(" ");
    if bad { Err(words) } else { Ok(words) }
}

fn newest<T>(steps: &[Step<T>]) -> Option<usize> {
    steps
        .iter()
        .rposition(|s| !s.tried)
        .or(steps.len().checked_sub(1))
}

fn listed<T>(steps: &[Step<T>]) -> Vec<String> {
    steps
        .iter()
        .map(|s| match s.tried {
            true => format!("{} (what was left)", s.what),
            false => s.what.clone(),
        })
        .collect()
}

impl Ferry {
    /// An action that can be taken back was done. Whatever adds one comes through here: what was
    /// undone before it can't be done again.
    pub(super) fn did(&mut self, what: String, u: Undo) {
        self.did_too(what, Some(u), vec![]);
    }

    /// `did`, for an action that changed texts in tabs too, or alone.
    pub(super) fn did_too(&mut self, what: String, act: Option<Undo>, tabs: Vec<InTab>) {
        self.undos.push(Step {
            what,
            act,
            tabs,
            tried: false,
        });
        self.redos.clear();
        self.acts += 1;
    }

    /// What Settings > History lists.
    pub(super) fn past(&self) -> crate::settings::Past {
        (listed(&self.undos), listed(&self.redos))
    }

    /// ⌘Z: takes back the newest action that can be, saying how it went in the active pane.
    pub(super) fn undo_last(&mut self, _: &UndoLast, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = newest(&self.undos) {
            self.undo_at(i, cx);
        }
    }

    /// ⇧⌘Z: does again what was undone last.
    pub(super) fn redo_last(&mut self, _: &RedoLast, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = newest(&self.redos) {
            self.redo_at(i, cx);
        }
    }

    /// Takes back action `i` of those that can be.
    pub(super) fn undo_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let pane = self.active_pane();
        if i >= self.undos.len() {
            return;
        }
        let Step {
            what, act, tabs, ..
        } = self.undos.remove(i);
        let (turned, left_tabs, why) = swap_tabs(tabs, cx);
        let acts = self.acts;
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let u = act.clone();
            let went = cx
                .background_executor()
                .spawn(async move { u.map(|u| undo::run(&st, &u)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (on_disk, back, left) = match went {
                    Some(w) => (Some(w.said), w.back, w.left),
                    None => (None, None, None),
                };
                if let (Some(u), Some(Ok(_))) = (&act, &on_disk) {
                    this.favs_follow(u, true, cx);
                }
                let in_tabs = (!turned.is_empty()).then(|| {
                    let n = count(turned.len(), "tab");
                    format!("Put the text back in {n}, not saved.")
                });
                let tried = left.is_some() || !left_tabs.is_empty();
                if tried {
                    let step = Step {
                        what: what.clone(),
                        act: left,
                        tabs: left_tabs,
                        tried,
                    };
                    this.undos.insert(i.min(this.undos.len()), step);
                }
                let (words, bad) = match said(on_disk, in_tabs, why, tried) {
                    Ok(m) => (m, false),
                    Err(e) => (format!("Couldn't undo “{what}”: {e}"), true),
                };
                if this.acts == acts && (back.is_some() || !turned.is_empty()) {
                    this.redos.push(Step {
                        what,
                        act: back,
                        tabs: turned,
                        tried: false,
                    });
                }
                pane.update(cx, |p, cx| p.tell(words, bad, cx));
                if let Some(u) = &act {
                    this.show_changed(u, cx);
                }
                cx.notify();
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
        let Step {
            what, act, tabs, ..
        } = self.redos.remove(i);
        let (turned, left_tabs, why) = swap_tabs(tabs, cx);
        let acts = self.acts;
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let went = cx
                .background_executor()
                .spawn(async move { act.map(|r| undo::redo(&st, &r)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (on_disk, back, left) = match went {
                    Some(w) => (Some(w.said), w.back, w.left),
                    None => (None, None, None),
                };
                let in_tabs = (!turned.is_empty()).then(|| {
                    let n = count(turned.len(), "tab");
                    format!("Replaced the text again in {n}, not saved.")
                });
                let tried = this.acts == acts && (left.is_some() || !left_tabs.is_empty());
                if tried {
                    let step = Step {
                        what: what.clone(),
                        act: left,
                        tabs: left_tabs,
                        tried,
                    };
                    this.redos.insert(i.min(this.redos.len()), step);
                }
                let (words, bad) = match said(on_disk, in_tabs, why, tried) {
                    Ok(m) => (m, false),
                    Err(e) => (format!("Couldn't redo “{what}”: {e}"), true),
                };
                pane.update(cx, |p, cx| p.tell(words, bad, cx));
                // Also when it stopped part way: that much can be undone.
                if let Some(u) = &back {
                    this.favs_follow(u, false, cx);
                    this.show_changed(u, cx);
                }
                if back.is_some() || !turned.is_empty() {
                    this.undos.push(Step {
                        what,
                        act: back,
                        tabs: turned,
                        tried: false,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Lists again the folders `u` changed, where they're shown.
    pub(super) fn show_changed(&self, u: &Undo, cx: &mut Context<Self>) {
        let dirs = u.folders();
        for p in self.every() {
            p.update(cx, |p, cx| {
                if dirs.iter().any(|(src, dir)| p.lists(src, dir)) {
                    p.load(cx);
                }
            });
        }
        self.reload_editors(u, cx);
        cx.notify();
    }

    /// The files whose text `u` changed, where they're open in the Editor without changes of
    /// their own, show what they are now.
    fn reload_editors(&self, u: &Undo, cx: &mut Context<Self>) {
        let Undo::Replaced { items } = u else {
            return;
        };
        let id = |path: &str| ferry_core::platform::file_id(&ferry_core::platform::native(path));
        let paths: HashSet<&str> = items.iter().map(|i| i.path.as_str()).collect();
        let ids: HashSet<(u64, u64)> = items.iter().filter_map(|i| id(&i.path)).collect();
        for p in self.every() {
            let editors: Vec<_> = p.read(cx).editors().cloned().collect();
            for ed in editors {
                let e = ed.read(cx);
                let path = e.path();
                if e.on_computer()
                    && (paths.contains(path) || id(path).is_some_and(|i| ids.contains(&i)))
                {
                    ed.update(cx, |e, cx| e.changed_on_disk(cx));
                }
            }
        }
    }
}
