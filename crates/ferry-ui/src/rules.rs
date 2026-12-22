//! Script rules (`--@on` lines, `ferry_core::scripts::rules`): the one runner the app starts,
//! what it's told of (fsd's changed folders, devices connected, copies finished) and what its
//! rules say, which goes to the window's notifications.

use ferry_core::device::Device;
use ferry_core::scripts::rules::{self, Ran, Runner};
use ferry_core::scripts::On;
use gpui::{App, EntityId, Global};
use std::sync::Arc;

/// The runner, once started.
pub struct Rules(pub Runner);

impl Global for Rules {}

/// How often folder rules' folders are listed again, whatever fsd says.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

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
    cx.spawn(async move |cx| loop {
        cx.background_executor().timer(LOOK_EVERY).await;
        cx.update(|cx| folders(None, cx));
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

/// The notes of a rule's run: what it told, its error, or what it changed.
pub fn notes(ran: &Ran) -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = ran
        .notices
        .iter()
        .map(|n| (format!("{}: {}", ran.script, n.text), false))
        .collect();
    if let Some(e) = &ran.error {
        v.push((format!("Rule {} ({}): {e}", ran.script, ran.why), true));
    } else if ran.changed > 0 && v.is_empty() {
        let n = ran.changed;
        v.push((
            format!(
                "Rule {} ({}) changed {n} {}.",
                ran.script,
                ran.why,
                if n == 1 { "file" } else { "files" }
            ),
            false,
        ));
    }
    v
}

fn tell(ran: Ran, cx: &mut App) {
    let notes = notes(&ran);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(error: Option<&str>, changed: u32, notices: &[&str]) -> Ran {
        Ran {
            at: 0,
            script: "Tidy".into(),
            on: "start".into(),
            why: "at start".into(),
            changed,
            error: error.map(String::from),
            output: vec![],
            notices: notices
                .iter()
                .map(|t| ferry_core::scripts::Notice {
                    text: t.to_string(),
                    paths: vec![],
                })
                .collect(),
        }
    }

    #[test]
    fn a_run_is_told_by_what_it_said_or_did() {
        assert!(notes(&ran(None, 0, &[])).is_empty());
        assert_eq!(
            notes(&ran(None, 2, &[])),
            [("Rule Tidy (at start) changed 2 files.".to_string(), false)]
        );
        assert_eq!(
            notes(&ran(None, 2, &["Done"])),
            [("Tidy: Done".to_string(), false)]
        );
        assert!(notes(&ran(Some("boom"), 0, &[]))[0].1);
    }
}
