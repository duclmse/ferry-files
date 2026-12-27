//! Script rules (`--@on` lines, `ferry_core::scripts::rules`): the one runner the app starts,
//! what it's told of (fsd's changed folders, devices connected, copies finished) and what its
//! rules say, which goes to the window's notifications.

use ferry_core::device::Device;
use ferry_core::scripts::On;
use ferry_core::scripts::rules::{self, Copied, Ran, Runner};
use gpui::{App, ClipboardEntry, EntityId, Global};
use std::sync::Arc;

/// The runner, once started.
pub struct Rules(pub Runner);

impl Global for Rules {}

/// How often folder rules' folders are listed again, whatever fsd says.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// How often the clipboard is looked at, while a rule is about it: no system tells every program
/// of a copy in the same way.
const CLIPBOARD_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// Who tells the rules' notes, to the notifications (no view: a number no entity has).
const TELLER: u64 = u64::MAX - 0x52554c45;

/// Starts the runner, with the script places Settings has; what it says is told as it comes.
pub fn start(pc: Arc<Device>, cx: &mut App) {
    if cx.try_global::<Rules>().is_some() {
        return;
    }
    let p = crate::settings::prefs_ref(cx);
    rules::set_places(p.script_places.clone(), Some(p.script_folder.clone()));
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Ran>();
    let runner = Runner::start(pc, move |ran| {
        let _ = tx.unbounded_send(ran);
    });
    cx.set_global(Rules(runner));
    // Folder rules' folders are looked at now and then too: fsd may not be running, or not
    // built in, and tells of changes only while it is.
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(LOOK_EVERY).await;
            cx.update(|cx| folders(None, cx));
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let mut last = None;
        loop {
            cx.background_executor().timer(CLIPBOARD_EVERY).await;
            cx.update(|cx| clipboard(&mut last, cx));
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        use futures::StreamExt;
        while let Some(ran) = rx.next().await {
            cx.update(|cx| tell(ran, cx));
        }
    })
    .detach();
}

fn tell(ran: Ran, cx: &mut App) {
    let notes = ran.notes();
    if notes.is_empty() {
        return;
    }
    let told = cx.default_global::<crate::told::Told>();
    for n in notes {
        told.queue
            .push((EntityId::from(TELLER), Some(n), "Rules".to_string()));
    }
    cx.refresh_windows();
}

/// Tells the `clipboard` rules what was copied since `last`, the clipboard's mark at the look
/// before. What's on it when the first such rule is turned on isn't new.
fn clipboard(last: &mut Option<u64>, cx: &App) {
    if !rules::wants_clipboard() {
        *last = None;
        return;
    }
    let now = crate::clipboard::mark(cx);
    let before = last.replace(now);
    if before.is_none_or(|b| b == now) || crate::clipboard::private() {
        return;
    }
    let files = crate::app::system_files();
    let copied = if files.is_empty() {
        match crate::app::system_item(cx) {
            Some(ClipboardEntry::Image(i)) => Copied::Picture(i.bytes, i.format.extension()),
            Some(ClipboardEntry::String(s)) => Copied::Text(s.text),
            _ => return,
        }
    } else {
        Copied::Files(files)
    };
    with(cx, |r| r.clipboard(copied));
}

fn with(cx: &App, f: impl FnOnce(&Runner)) {
    if let Some(r) = cx.try_global::<Rules>() {
        f(&r.0);
    }
}

/// The script places changed, or a script did: the rules are read again.
pub fn places_changed(places: Vec<String>, folder: String, cx: &App) {
    rules::set_places(places, Some(folder));
    with(cx, |r| r.refresh());
}

/// The rules were changed by hand (one turned on or off, all off).
pub fn refresh(cx: &App) {
    with(cx, |r| r.refresh());
}

/// These folders of the computer changed (None: any may have).
pub fn folders(dirs: Option<Vec<String>>, cx: &App) {
    with(cx, |r| r.folders(dirs));
}

/// A device was connected: `root` is its first folder.
pub fn device(dev: Arc<Device>, root: String, cx: &App) {
    with(cx, |r| {
        r.device(On {
            dev,
            dir: root,
            items: vec![],
            searched: None,
        })
    });
}

/// A copy or move of `from` (on `dev`) into `to` failed or skipped files: `error` says why.
pub fn failed(dev: Arc<Device>, to: String, from: Vec<String>, error: String, cx: &App) {
    with(cx, |r| {
        r.failed(
            On {
                dev,
                dir: to.clone(),
                items: from,
                searched: None,
            },
            to,
            error,
        )
    });
}

/// The preview shows the file `path` of `dev`.
pub fn opened(dev: Arc<Device>, path: String, cx: &App) {
    with(cx, |r| {
        r.opened(On {
            dev,
            dir: ferry_core::device::dirname(&path),
            items: vec![path],
            searched: None,
        })
    });
}

/// Files were copied or moved into `dir`: `made` are where they are now.
pub fn copied(dev: Arc<Device>, dir: String, made: Vec<String>, cx: &App) {
    if made.is_empty() {
        return;
    }
    with(cx, |r| {
        r.copied(On {
            dev,
            dir,
            items: made,
            searched: None,
        })
    });
}
