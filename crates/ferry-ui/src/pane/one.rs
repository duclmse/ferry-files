//! A pane that shows one thing without its folder: a text file in the editor, a document in the
//! preview, or two texts compared. The file is one of the Editor view's tabs (`docs`), so saving,
//! asking about unsaved changes and following a renamed file are the Editor's; another file opened
//! in the pane makes it the whole Editor.

use super::timeline::note_in;
use super::*;
use crate::diff_view::{DiffDoc, DiffEvent, DiffView};
use ferry_core::diff;
use ferry_core::local_history::{self, Resource};
use serde::{Deserialize, Serialize};

/// What such a pane opens, and opens again the next time Ferry starts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Opening {
    /// A file, in the editor.
    Text(String),
    /// A file, in the preview.
    File(String),
    /// Two texts, the older first.
    Compare(Half, Half),
}

/// One of two texts compared.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Half {
    File(String),
    /// A save kept in the local history.
    Save(Box<Resource>, Box<local_history::Entry>),
}

impl Half {
    fn path(&self) -> &str {
        match self {
            Half::File(p) => p,
            Half::Save(r, _) => &r.path,
        }
    }

    /// Its name, after its folder's when `long`: for two files of one name.
    fn name(&self, long: bool) -> String {
        match self {
            Half::File(p) if long => format!("{}/{}", basename(&dirname(p)), basename(p)),
            Half::File(p) => basename(p).to_string(),
            Half::Save(_, e) => format!("{} {}", e.source, folder::date(e.time)),
        }
    }

    /// Its text, and when it was changed. Slow: off the UI thread.
    fn read(&self, dev: &Device) -> Result<(String, i64), String> {
        match self {
            Half::File(p) => {
                let e = dev.stat(p).map_err(|e| e.to_string())?;
                let e = e.ok_or_else(|| gone(p))?;
                if e.dir {
                    return Err(format!("{} is a folder.", e.name));
                }
                Ok((crate::preview::read_text(dev, &e)?, e.mtime))
            }
            Half::Save(r, e) => {
                let s = local_history::read(r, e)?;
                let s = s.strip_prefix('\u{feff}').unwrap_or(&s);
                Ok((s.replace("\r\n", "\n"), e.time))
            }
        }
    }
}

fn gone(path: &str) -> String {
    format!("{} isn't there any more.", basename(path))
}

impl Opening {
    pub fn kind(&self) -> TabKind {
        match self {
            Opening::Text(_) => TabKind::Editor,
            Opening::File(_) => TabKind::Document,
            Opening::Compare(..) => TabKind::Compare,
        }
    }

    /// The file it's about: of two compared, the newer.
    pub fn path(&self) -> &str {
        match self {
            Opening::Text(p) | Opening::File(p) => p,
            Opening::Compare(_, b) => b.path(),
        }
    }

    pub fn name(&self) -> String {
        match self {
            Opening::Text(p) | Opening::File(p) => basename(p).to_string(),
            Opening::Compare(a, b) => {
                let long = a.name(false) == b.name(false);
                format!("{} ↔ {}", a.name(long), b.name(long))
            }
        }
    }
}

/// The state of a pane showing one thing.
pub(super) struct One {
    pub(super) what: Opening,
    /// Why it couldn't be opened.
    pub(super) failed: Option<String>,
    /// Two texts compared: the lines, whether they're the same, and whether every line shows.
    diff: Option<Entity<DiffView>>,
    same: bool,
    whole: bool,
    /// Bumped by each comparison, so only the last one's answer lands.
    asked: usize,
}

impl Pane {
    /// Whether it shows files: a folder's, or a search's. Not a database, nor one file alone.
    pub(crate) fn shows_files(&self) -> bool {
        self.dbv.is_none() && self.one.is_none()
    }

    /// The one thing it shows, if it shows no folder.
    pub(crate) fn one(&self) -> Option<&Opening> {
        self.one.as_ref().map(|o| &o.what)
    }

    /// The files another pane could show from here, with their sizes: the one shown alone, or
    /// the ones picked. Nothing when more than `most` are picked, or a folder is.
    pub(crate) fn at_hand(&self, most: usize, cx: &App) -> Vec<(String, u64)> {
        match self.one() {
            Some(Opening::Compare(Half::File(a), Half::File(b))) if most > 1 => {
                return vec![(a.clone(), 0), (b.clone(), 0)];
            }
            Some(o) => return vec![(o.path().to_string(), 0)],
            None => {}
        }
        if self.dbv.is_some() || self.view == View::Code || self.selected.len() > most {
            let ed = self.shown_file(cx).filter(|_| self.view == View::Code);
            return ed.into_iter().map(|p| (p, 0)).collect();
        }
        let picked = self.chosen();
        match picked.iter().any(|e| e.dir) {
            true => vec![],
            false => picked.into_iter().map(|e| (e.path, e.size)).collect(),
        }
    }

    /// Shows `what` alone, in place of the folder.
    pub(crate) fn open_one(&mut self, what: Opening, cx: &mut Context<Self>) {
        self.view = View::Code;
        self.focus_next = true;
        self.one = Some(One {
            what: what.clone(),
            failed: None,
            diff: None,
            same: false,
            whole: false,
            asked: 0,
        });
        match what {
            Opening::Text(path) => self.open_text(path, true, cx),
            Opening::File(path) => self.open_document(path, cx),
            Opening::Compare(..) => self.compare_one(true, cx),
        }
        cx.notify();
    }

    fn open_document(&mut self, path: String, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let got = cx
                .background_executor()
                .spawn(async move { dev.stat(&p).map_err(|e| e.to_string()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Something else was opened in it meanwhile.
                if this.one() != Some(&Opening::File(path.clone())) {
                    return;
                }
                match got {
                    Ok(Some(e)) if !e.dir => {
                        this.peek_doc(e, cx);
                        this.keep_peek(cx);
                    }
                    Ok(Some(_)) => this.one_failed(format!("{} is a folder.", basename(&path))),
                    Ok(None) => this.one_failed(gone(&path)),
                    Err(e) => this.one_failed(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Why the pane's one file couldn't be shown, said in its place.
    pub(super) fn one_failed(&mut self, why: String) {
        if let Some(o) = &mut self.one {
            o.failed = Some(why);
        }
    }

    /// Reads the two texts and compares them; `sort` puts the older file first.
    fn compare_one(&mut self, sort: bool, cx: &mut Context<Self>) {
        let Some(One {
            what: Opening::Compare(a, b),
            whole,
            asked,
            ..
        }) = &mut self.one
        else {
            return;
        };
        *asked += 1;
        let (a, b, whole, asked, dev) = (a.clone(), b.clone(), *whole, *asked, self.dev.clone());
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let (mut old, mut new) = (a.read(&dev)?, b.read(&dev)?);
                    let turn = sort && old.1 > new.1;
                    if turn {
                        std::mem::swap(&mut old, &mut new);
                    }
                    let newer = if turn { &a } else { &b };
                    let keep = if whole { usize::MAX } else { diff::CONTEXT };
                    let mut d = diff::lines_with(&old.0, &new.0, keep);
                    if d.added == 0 && d.gone == 0 && !whole {
                        d = diff::lines_with(&old.0, &new.0, usize::MAX);
                    }
                    Ok::<_, String>((DiffDoc::of_diff(basename(newer.path()), d), turn))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(o) = this.one.as_mut().filter(|o| o.asked == asked) else {
                    return;
                };
                match got {
                    Ok((d, turn)) => {
                        if let Opening::Compare(a, b) = &mut o.what
                            && turn
                        {
                            std::mem::swap(a, b);
                        }
                        o.failed = None;
                        o.same = d.added() == 0 && d.gone() == 0;
                        let v = cx.new(|cx| DiffView::new(d, cx));
                        cx.subscribe(&v, |_, _, _: &DiffEvent, cx| cx.emit(PaneEvent::Moved))
                            .detach();
                        o.diff = Some(v);
                        cx.emit(PaneEvent::Moved);
                    }
                    Err(e) => (o.diff, o.failed) = (None, Some(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The pane's one file is the Editor's tab, whose name may have changed; with a second one
    /// open, the pane is the whole Editor.
    pub(super) fn sync_one(&mut self, cx: &App) {
        let Some(o) = &self.one else { return };
        if matches!(o.what, Opening::Compare(..)) {
            return;
        }
        if self.docs.len() + usize::from(self.peek.is_some()) > 1 {
            self.one = None;
            return;
        }
        let what = match (self.docs.first(), &self.peek) {
            (Some(Doc::Text { ed, .. }), _) => Opening::Text(ed.read(cx).path().to_string()),
            (Some(Doc::File(e, _)), _) | (None, Some((e, _))) => Opening::File(e.path.clone()),
            _ => return,
        };
        if let Some(o) = &mut self.one {
            o.what = what;
        }
    }

    /// Two files compared follow one renamed or moved.
    pub(super) fn one_moved(&mut self, moved: impl Fn(&str) -> Option<String>) {
        if let Some(One {
            what: Opening::Compare(a, b),
            ..
        }) = &mut self.one
        {
            for h in [a, b] {
                if let Half::File(p) = h
                    && let Some(to) = moved(p)
                {
                    *p = to;
                }
            }
        }
    }

    /// The one thing shown put away: the folder's files again, as a list.
    pub(crate) fn drop_one(&mut self, cx: &mut Context<Self>) {
        if self.one.take().is_none() {
            return;
        }
        self.set_view(View::List, cx);
        self.focus_next = true;
        cx.notify();
    }

    /// Why the pane can't become something else now, if it can't: changes not saved, or work
    /// going on in it.
    pub(crate) fn held(&self, cx: &App) -> Option<String> {
        if let Some(words) = self.unsaved(cx) {
            return Some(words);
        }
        let what = if let Some(w) = self.doing_now() {
            let w = w.trim_end_matches(['…', '.', ' ']);
            return Some(format!(
                "This pane is still working ({w}). Wait for it to finish, then change the pane."
            ));
        } else if self.editors().any(|e| e.read(cx).busy()) {
            "A file is still being saved or read in this pane."
        } else if self.dbv.as_ref().is_some_and(|d| d.0.read(cx).working()) {
            "The database is still working in this pane."
        } else if self.script_running(cx) {
            "A script is still running in this pane."
        } else if self.has_sync_bar() {
            "Folders are being compared to sync them in this pane. Close that first."
        } else {
            return None;
        };
        Some(match what.ends_with("first.") {
            true => what.to_string(),
            false => format!("{what} Wait for it to finish, then change the pane."),
        })
    }

    /// The keyboard back in what the pane shows, after its status bar's button had it: a refusal
    /// to change it is often followed by ⌘S.
    pub(crate) fn keep_keys(&mut self, cx: &mut Context<Self>) {
        self.focus_next = self.view == View::Code;
        cx.notify();
    }

    /// ⌘W in a pane showing one thing: its file's own close, which asks about changes.
    fn close_one(&mut self, cx: &mut Context<Self>) {
        if self.docs.is_empty() && self.peek.is_none() {
            cx.emit(PaneEvent::DbClosed);
        } else {
            self.close_shown_doc(cx);
        }
    }

    /// The pane, when it shows one thing: its name and Close, it, and the status bar.
    pub(super) fn one_view(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        self.owed_git(cx);
        let t = theme(cx);
        let body = self.one_body(cx);
        div()
            .id("pane")
            .role(gpui::Role::Group)
            .aria_label(self.tab_name(cx))
            .track_focus(&crate::reach::stop(&self.focus))
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &crate::editor::NextChange, w, cx| {
                this.go_to_change(false, w, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::editor::PrevChange, w, cx| {
                this.go_to_change(true, w, cx)
            }))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(|this, _: &crate::app::CloseTab, _, cx| this.close_one(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Activated)),
            )
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .text_color(t.text)
            .child(self.one_bar(cx))
            .child(body)
            .children(self.script_strip(cx))
            .child(self.one_status(cx))
            .into_any_element()
    }

    fn one_body(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let Some(o) = &self.one else {
            return gpui::Empty.into_any_element();
        };
        let shown: Option<gpui::AnyView> = match (&o.diff, self.docs.first(), &self.peek) {
            (Some(v), ..) => Some(v.clone().into()),
            (_, Some(Doc::Text { ed, .. }), _) => Some(ed.clone().into()),
            (_, Some(Doc::File(_, pv)), _) | (.., Some((_, pv))) => Some(pv.clone().into()),
            _ => None,
        };
        let body = div()
            .debug_selector(|| "one-body".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col();
        match (&o.failed, shown) {
            (Some(why), _) => body.child(note_in(t, why)),
            (_, Some(v)) => body.child(v),
            _ => body.child(note_in(t, "Opening…")),
        }
        .into_any_element()
    }

    fn one_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let Some(o) = &self.one else {
            return gpui::Empty.into_any_element();
        };
        let compare = matches!(o.what, Opening::Compare(..));
        let same = o.same;
        let whole = o.whole;
        let tip = self.tab_tip(cx);
        div()
            .debug_selector(|| "one-bar".into())
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(36.))
            .border_b_1()
            .border_color(t.line)
            .when_some(self.place, |d, at| {
                let grip = crate::app::pane_grip(cx.entity_id(), self.tab_name(cx), t);
                d.pl_1()
                    .child(grip.debug_selector(move || format!("grip-pane-{at}")))
            })
            .child(
                div()
                    .id("one-name")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.tab_name(cx))
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx)),
            )
            // How many changed is in the comparison's own bar.
            .when(compare && o.diff.is_some() && same, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(t.muted)
                        .child("The same"),
                )
            })
            .when(compare && o.diff.is_some() && !same, |d| {
                d.child(word_button(
                    "one-whole",
                    None,
                    if whole { "Changes only" } else { "Whole file" },
                    false,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(o) = &mut this.one {
                            o.whole = !whole;
                        }
                        this.compare_one(false, cx)
                    }),
                ))
            })
            .when(compare, |d| {
                d.child(icon_button(
                    "one-again",
                    Icon::Refresh,
                    "Read both again and compare",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.compare_one(false, cx)),
                ))
            })
            .when_some(self.place, |d, at| {
                d.child(
                    div()
                        .debug_selector(move || format!("close-pane-{at}"))
                        .child(icon_button(
                            "close-pane",
                            Icon::Close,
                            keys("Close pane (⌘W)", "Close pane (Ctrl+W)"),
                            true,
                            t,
                            cx.listener(|_, _, _, cx| cx.emit(PaneEvent::ClosePane)),
                        )),
                )
            })
            .into_any_element()
    }
}
