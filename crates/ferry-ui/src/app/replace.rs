//! Replace in folder, once asked: what's open with changes not saved is changed in its tab, the
//! rest on the disk by ferry-core, off the UI thread.

use super::history::InTab;
use super::*;
use crate::ask::{self, Ask};
use crate::file_editor::FileEditor;
use crate::find_in::{Plan, count, grouped, matches};
use crate::pane::keys;
use ferry_core::find_in::Found;
use ferry_core::find_in::replace::{Replace, Report};
use std::cell::RefCell;
use std::rc::Rc;

/// A file with changes not saved, and the editors holding it.
struct Tabbed {
    found: Found,
    editors: Vec<Entity<FileEditor>>,
}

/// Which of the files to replace in are written where.
#[derive(Default)]
struct Routes {
    disk: Vec<Found>,
    tabs: Vec<Tabbed>,
    /// Left as they are, and why.
    left: Vec<(String, String)>,
}

/// What was changed in tabs, and what's said of the search that listed it.
struct Said {
    files: usize,
    matches: usize,
    left: Vec<(String, String)>,
    unlisted: Option<String>,
    /// How to take back what was changed in tabs.
    tabs: Vec<InTab>,
}

impl Ferry {
    /// Replace… was pressed in Find in folder `v`.
    pub(super) fn ask_replace(&mut self, v: &Entity<FindInView>, cx: &mut Context<Self>) {
        if self.replacing || ask::asking(cx) {
            return;
        }
        let Some(plan) = v.read(cx).plan(cx) else {
            return;
        };
        let title = format!(
            "Replace {} in {}?",
            matches(plan.matches),
            count(plan.files.len(), "file")
        );
        let becomes = match plan.with.as_str() {
            "" => "is taken out".to_string(),
            with => format!("becomes “{with}”"),
        };
        let mut body = format!(
            "Each match listed and ticked {becomes}. A file changed since the search is left as \
             it is. {} puts the files back.",
            keys("⌘Z", "Ctrl+Z")
        );
        if !self
            .route(&plan, plan.files.iter().map(copy), cx)
            .tabs
            .is_empty()
        {
            body.push_str(" Files with changes not saved are changed in their tab, and not saved.");
        }
        if plan.unticked > 0 {
            body.push_str(&format!(
                " {} left as they are.",
                count(plan.unticked, "unticked line")
            ));
        }
        if let Some(more) = unlisted(&plan) {
            body.push(' ');
            body.push_str(&more);
        }
        let (me, v, plan) = (cx.entity(), v.clone(), Rc::new(RefCell::new(Some(plan))));
        Ask::new(title, body, "Replace", move |window, cx| {
            if let Some(plan) = plan.borrow_mut().take() {
                // Out of the fields, where ⌘Z would take back typing instead.
                v.update(cx, |v, cx| v.focus_list(window, cx));
                me.update(cx, |this, cx| this.replace(&v, plan, cx));
            }
        })
        .show(cx);
    }

    /// Sorts `files` of `plan` into those open with changes not saved and those to write.
    fn route(&self, plan: &Plan, files: impl Iterator<Item = Found>, cx: &App) -> Routes {
        let id = |path: &str| ferry_core::platform::file_id(&ferry_core::platform::native(path));
        let mut dirty = Vec::new();
        for p in self.every() {
            for ed in p.read(cx).editors() {
                let e = ed.read(cx);
                if e.on_computer() && e.is_dirty(cx) {
                    dirty.push((e.path().to_string(), id(e.path()), ed.clone()));
                }
            }
        }
        let top = plan.root.trim_end_matches('/');
        let mut routes = Routes::default();
        // The files in tabs already taken, by the name they were listed under.
        let mut taken: Vec<(Vec<gpui::EntityId>, String)> = Vec::new();
        for found in files {
            if dirty.is_empty() {
                routes.disk.push(found);
                continue;
            }
            let path = format!("{top}/{}", found.path);
            let this = id(&path);
            let editors: Vec<_> = dirty
                .iter()
                .filter(|(p, i, _)| *p == path || (this.is_some() && *i == this))
                .map(|(_, _, ed)| ed.clone())
                .collect();
            if editors.is_empty() {
                routes.disk.push(found);
                continue;
            }
            let ids: Vec<_> = editors.iter().map(|e| e.entity_id()).collect();
            if let Some((_, first)) = taken.iter().find(|(t, _)| *t == ids) {
                let why = format!("is the same file as {first}, which was dealt with");
                routes.left.push((found.path, why));
                continue;
            }
            taken.push((ids, found.path.clone()));
            routes.tabs.push(Tabbed { found, editors });
        }
        routes
    }

    /// Does what was asked.
    fn replace(&mut self, v: &Entity<FindInView>, mut plan: Plan, cx: &mut Context<Self>) {
        if self.replacing {
            return;
        }
        let pane = self.active_pane();
        let replace =
            match Replace::new(&plan.ask, &plan.with).map(|r| r.keeping_case(plan.keep_case)) {
                Ok(r) => r,
                Err(e) => {
                    pane.update(cx, |p, cx| p.tell(e, true, cx));
                    return;
                }
            };
        let files = std::mem::take(&mut plan.files);
        let routes = self.route(&plan, files.into_iter(), cx);
        let mut said = Said {
            files: 0,
            matches: 0,
            left: routes.left,
            unlisted: unlisted(&plan),
            tabs: vec![],
        };
        for tab in routes.tabs {
            match in_tabs(&replace, &tab, cx) {
                Ok((n, tabs)) => {
                    said.files += 1;
                    said.matches += n;
                    said.tabs.extend(tabs);
                }
                Err(why) => said.left.push((tab.found.path, why)),
            }
        }
        let searched = plan.ask.text.clone();
        let disk = routes.disk;
        if disk.is_empty() {
            self.replaced(v, &pane, &searched, None, said, cx);
            return;
        }

        let id = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        self.jobs.push(Job {
            id,
            doing: format!("Replacing in {}", count(disk.len(), "file")),
            to: Some(super::place_of("pc", "", &plan.root)),
            waits: "Starting…",
            progress: progress.clone(),
            stop: stop.clone(),
            rate: Default::default(),
            again: None,
        });
        self.replacing = true;
        v.update(cx, |v, cx| v.set_busy(true, cx));
        cx.notify();
        let ticking = self.jobs.len() == 1;
        let (st, root, v) = (self.st.clone(), plan.root, v.clone());
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move {
                    replace.on_disk(&st.pc, &root, &disk, id, &stop, |p| {
                        if let Ok(mut slot) = progress.lock() {
                            *slot = Some(p);
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.jobs.retain(|j| j.id != id);
                this.replacing = false;
                v.update(cx, |v, cx| v.set_busy(false, cx));
                this.replaced(&v, &pane, &searched, Some(report), said, cx);
            });
        })
        .detach();
        if ticking {
            Self::tick(cx);
        }
    }

    /// Keeps the Undo, says how it went and searches again.
    fn replaced(
        &mut self,
        v: &Entity<FindInView>,
        pane: &Entity<Pane>,
        searched: &str,
        report: Option<Report>,
        said: Said,
        cx: &mut Context<Self>,
    ) {
        let mut words = Vec::new();
        let mut left = said.left;
        let (mut written, mut undo) = (0, None);
        if let Some(r) = report {
            if r.not_reached > 0 {
                words.push(format!(
                    "Stopped: {} not reached.",
                    count(r.not_reached, "file")
                ));
            }
            if !r.changed.is_empty() {
                let n = r.changed.iter().map(|(_, n)| n).sum();
                words.push(format!(
                    "Replaced {} in {}.",
                    matches(n),
                    count(r.changed.len(), "file")
                ));
            }
            left.extend(r.left);
            written = r.changed.len();
            undo = r.undo;
        }
        if said.files > 0 {
            words.push(format!(
                "Replaced {} in {} with changes not saved: in the tab, not saved.",
                matches(said.matches),
                count(said.files, "file")
            ));
        }
        if let Some(undo) = &undo {
            self.show_changed(undo, cx);
        }
        if undo.is_some() || !said.tabs.is_empty() {
            words.push(format!("{} puts it back.", keys("⌘Z", "Ctrl+Z")));
            self.did_too(what(searched, written + said.files), undo, said.tabs);
        }
        if words.is_empty() {
            words.push("Nothing was changed.".into());
        }
        let bad = !left.is_empty();
        if bad {
            words.push(left_as_they_were(&left));
        }
        words.extend(said.unlisted);
        let words = words.join(" ");
        pane.update(cx, |p, cx| p.tell(words, bad, cx));
        v.update(cx, |v, cx| v.again(cx));
        cx.notify();
    }
}

/// Changes the file in the editors holding it, as one step of each to undo; all of them, or
/// none. How many matches, and how to take it back.
fn in_tabs(
    replace: &Replace,
    tab: &Tabbed,
    cx: &mut Context<Ferry>,
) -> Result<(usize, Vec<InTab>), String> {
    let mut changed = Vec::new();
    for ed in &tab.editors {
        let e = ed.read(cx);
        if e.busy() {
            return Err("is being saved or read: try again".into());
        }
        let text = e.text.read(cx);
        let old = text.saved_text();
        let (new, n) = replace.text(&old, &tab.found.lines)?;
        if let Err(at) = text.encoding.encode(&new) {
            let c = new[at..].chars().next().unwrap_or_default();
            return Err(format!("is {}, which has no “{c}”", text.encoding.label()));
        }
        changed.push((ed, e.text.clone(), old, new, n));
    }
    let n = changed.first().map_or(0, |c| c.4);
    let mut tabs = Vec::new();
    for (ed, text, old, new, _) in changed {
        if new == old {
            continue;
        }
        text.update(cx, |e, cx| e.put_text(new, cx));
        tabs.push(InTab {
            file: ed.downgrade(),
            now: text.read(cx).saved_text().into(),
            other: old.into(),
        });
    }
    Ok((n, tabs))
}

fn copy(f: &Found) -> Found {
    Found {
        path: f.path.clone(),
        encoding: f.encoding,
        stamp: f.stamp,
        unsaved: f.unsaved,
        document: f.document,
        lines: f.lines.clone(),
    }
}

/// What Settings > History calls it.
fn what(searched: &str, files: usize) -> String {
    let mut text: String = searched.chars().take(40).collect();
    if text.len() < searched.len() {
        text.push('…');
    }
    format!("Replaced “{text}” in {}", count(files, "file"))
}

/// What the search didn't list, which is never changed.
fn unlisted(plan: &Plan) -> Option<String> {
    let mut said = Vec::new();
    match plan.done {
        None => said.push("The search was stopped: only what it listed is changed.".to_string()),
        Some(d) => {
            if d.full || d.limited {
                said.push("There's more than the search listed, which isn't changed.".to_string());
            }
            let skipped = d.big + d.binary + d.unreadable + d.cloud;
            if skipped > 0 {
                said.push(format!(
                    "{} the search skipped {} changed.",
                    count(skipped, "file"),
                    if skipped == 1 { "isn't" } else { "aren't" }
                ));
            }
            if d.unread_folders > 0 {
                said.push(format!(
                    "{} couldn't be searched.",
                    count(d.unread_folders, "folder")
                ));
            }
        }
    }
    (!said.is_empty()).then(|| said.join(" "))
}

/// The files left, by name and why: the first few, then how many more.
fn left_as_they_were(left: &[(String, String)]) -> String {
    const NAMED: usize = 5;
    let mut s = String::from("Left as they were: ");
    let named: Vec<String> = left
        .iter()
        .take(NAMED)
        .map(|(path, why)| format!("{path} {why}"))
        .collect();
    s.push_str(&named.join("; "));
    if left.len() > NAMED {
        s.push_str(&format!("; and {} more", grouped(left.len() - NAMED)));
    }
    s.push('.');
    s
}
