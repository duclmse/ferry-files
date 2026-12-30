//! fsd's code index as the app asks it, through one seam so the window tests have their own,
//! and what asking to index a folder does, wherever it's asked from.

use ferry_core::find_in::{self, Done, Found, Query, Unsaved};
use ferry_core::fsd::code::{self, CodeOf};
use ferry_core::walk;
use fs_protocol::code::{CodeFolder, CodeState};
use gpui::{App, Context, Global};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// What the app asks of fsd about code folders. Each may wait for fsd: not on the UI thread.
pub trait Api: Send + Sync {
    fn of(&self, dir: &str) -> Option<CodeOf>;
    fn folders(&self) -> Result<Option<Vec<CodeFolder>>, String>;
    fn add(&self, dir: &str, watch: bool) -> Result<Vec<CodeFolder>, String>;
    fn remove(&self, dir: &str) -> Result<Vec<CodeFolder>, String>;
    /// Find in folder, with the index where it can answer.
    fn search(
        &self,
        root: &str,
        options: walk::Options,
        unsaved: &HashMap<String, Unsaved>,
        query: &Query,
        stop: &AtomicBool,
        emit: &(dyn Fn(Found) + Sync),
    ) -> Result<Done, String>;
}

/// The fsd of this computer.
#[cfg_attr(test, allow(dead_code))]
struct Fsd;

impl Api for Fsd {
    fn of(&self, dir: &str) -> Option<CodeOf> {
        code::of(dir)
    }
    fn folders(&self) -> Result<Option<Vec<CodeFolder>>, String> {
        code::folders()
    }
    fn add(&self, dir: &str, watch: bool) -> Result<Vec<CodeFolder>, String> {
        code::add(dir, watch)
    }
    fn remove(&self, dir: &str) -> Result<Vec<CodeFolder>, String> {
        code::remove(dir)
    }
    fn search(
        &self,
        root: &str,
        options: walk::Options,
        unsaved: &HashMap<String, Unsaved>,
        query: &Query,
        stop: &AtomicBool,
        emit: &(dyn Fn(Found) + Sync),
    ) -> Result<Done, String> {
        find_in::in_folder_indexed(root, options, unsaved, query, stop, emit)
    }
}

/// No fsd: what the tests have unless they set their own, so they never ask the user's.
#[cfg(test)]
struct Nothing;

#[cfg(test)]
impl Api for Nothing {
    fn of(&self, _: &str) -> Option<CodeOf> {
        None
    }
    fn folders(&self) -> Result<Option<Vec<CodeFolder>>, String> {
        Ok(None)
    }
    fn add(&self, _: &str, _: bool) -> Result<Vec<CodeFolder>, String> {
        Err("No Ferry Service.".into())
    }
    fn remove(&self, _: &str) -> Result<Vec<CodeFolder>, String> {
        Err("No Ferry Service.".into())
    }
    fn search(
        &self,
        root: &str,
        options: walk::Options,
        unsaved: &HashMap<String, Unsaved>,
        query: &Query,
        stop: &AtomicBool,
        emit: &(dyn Fn(Found) + Sync),
    ) -> Result<Done, String> {
        find_in::in_folder(root, options, unsaved, query, stop, emit)
    }
}

/// Stands in for fsd: a test's own.
pub struct Seam(pub Arc<dyn Api>);

impl Global for Seam {}

pub fn api(cx: &App) -> Arc<dyn Api> {
    if let Some(s) = cx.try_global::<Seam>() {
        return s.0.clone();
    }
    #[cfg(test)]
    return Arc::new(Nothing);
    #[cfg(not(test))]
    Arc::new(Fsd)
}

/// The projects asked about, or being looked at to ask, in this run: by every window.
#[derive(Default)]
pub struct Asked(pub HashSet<String>);

impl Global for Asked {}

pub fn name(dir: &str) -> String {
    crate::pane::folder_name(ferry_core::platform::COMPUTER, dir).to_string()
}

pub fn state_words(state: CodeState) -> &'static str {
    match state {
        CodeState::Ready => "Ready",
        CodeState::Reading => "Reading files…",
        CodeState::Offline => "Offline",
        _ => "Not indexed",
    }
}

/// A view told what comes of it: the words, and whether something went wrong.
pub type Told<V> = fn(&mut V, (String, bool), &mut Context<V>);

/// Has the code of `dir` indexed, asking first where its folder has to be watched too.
pub fn index<V: 'static>(dir: String, told: Told<V>, cx: &mut Context<V>) {
    let api = api(cx);
    cx.spawn(async move |this, cx| {
        let d = dir.clone();
        let of = cx.background_executor().spawn(async move { api.of(&d) });
        let of = of.await;
        let _ = this.update(cx, |this, cx| match of {
            None => told(
                this,
                (format!("Ferry Service can't index {}.", name(&dir)), true),
                cx,
            ),
            Some(of) if of.folder.is_some() => told(
                this,
                (format!("{} is already indexed.", name(&dir)), false),
                cx,
            ),
            Some(of) if of.watched => add(dir, false, told, cx),
            Some(_) => {
                let me = cx.entity().downgrade();
                crate::ask::Ask::new(
                    format!("Index the code in {}?", name(&dir)),
                    "Ferry Service will watch the folder too, so searches find its files.",
                    "Index",
                    move |_, cx| {
                        let _ = me.update(cx, |_, cx| add(dir.clone(), true, told, cx));
                    },
                )
                .icon(crate::icons::Icon::Search)
                .show(cx);
            }
        });
    })
    .detach();
}

/// Has the code of `dir` indexed, its folder watched first with `watch` (the user was told).
pub fn add<V: 'static>(dir: String, watch: bool, told: Told<V>, cx: &mut Context<V>) {
    let api = api(cx);
    // Told after this: the view may be being updated by the caller.
    cx.spawn(async move |this, cx| {
        let n = name(&dir);
        let _ = this.update(cx, |this, cx| {
            told(this, (format!("Adding {n}…"), false), cx)
        });
        let d = dir.clone();
        let ask = async move { api.add(&d, watch) };
        let done = cx.background_executor().spawn(ask).await;
        if done.is_ok() {
            cx.update(|cx| {
                let mut p = crate::settings::prefs(cx);
                p.code_asked.insert(dir);
                cx.set_global(p);
            });
        }
        let _ = this.update(cx, |this, cx| {
            let said = match done {
                Ok(_) => (format!("Ferry Service is reading the code in {n}."), false),
                Err(e) => (format!("Couldn't index {n}: {e}"), true),
            };
            told(this, said, cx);
        });
    })
    .detach();
}

/// Asks, then has fsd forget the index of the code folder `folder` (as `folders` gives it).
pub fn ask_stop<V: 'static>(folder: String, told: Told<V>, cx: &mut Context<V>) {
    let me = cx.entity().downgrade();
    crate::ask::Ask::new(
        format!("Stop indexing the code in {}?", name(&folder)),
        "Only the index is deleted. Your files stay as they are, and searches there read them \
         again.",
        "Stop indexing",
        move |_, cx| {
            let _ = me.update(cx, |_, cx| remove(folder.clone(), told, cx));
        },
    )
    .icon(crate::icons::Icon::Search)
    .show(cx);
}

fn remove<V: 'static>(folder: String, told: Told<V>, cx: &mut Context<V>) {
    let api = api(cx);
    // Stopped by choice: not offered again as the project opens.
    let mut p = crate::settings::prefs(cx);
    p.code_asked.insert(folder.clone());
    cx.set_global(p);
    cx.spawn(async move |this, cx| {
        let n = name(&folder);
        let ask = async move { api.remove(&folder) };
        let done = cx.background_executor().spawn(ask).await;
        let _ = this.update(cx, |this, cx| {
            let said = match done {
                Ok(_) => (format!("Ferry Service stopped indexing {n}."), false),
                Err(e) => (format!("Couldn't stop indexing {n}: {e}"), true),
            };
            told(this, said, cx);
        });
    })
    .detach();
}
