//! The question before a signed archive (an app's APK or IPA, a signed JAR) is changed: its
//! signature no longer fits it after. Asked once an archive while Ferry runs.

use super::Ask;
use crate::icons::Icon;
use ferry_core::device::{Device, basename};
use ferry_core::inside;
use gpui::{App, BorrowAppContext};
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;

/// Archives, each by its device and path.
#[derive(Default)]
struct Told {
    /// Signed, and to be changed all the same.
    yes: HashSet<(String, String)>,
    /// Just looked at: let through once, as another file may have its place next time.
    once: HashSet<(String, String)>,
}

impl gpui::Global for Told {}

/// Looks for signed archives before a change at `places` (files and folders, on their devices).
/// False when there's none to look at: go on. True when it looks first: `go`, which is to start
/// the same again, is called once that's done, unless the user says no.
pub fn first(
    places: &[(Arc<Device>, String)],
    cx: &mut App,
    go: impl FnOnce(&mut App) + 'static,
) -> bool {
    let mut look = vec![];
    let told = cx.default_global::<Told>();
    for (dev, path) in places {
        let Some((archive, _)) = inside::split(path).filter(|_| inside::can_change(path)) else {
            continue;
        };
        let key = (dev.place(), archive.to_string());
        let known = look.iter().any(|(_, _, k)| *k == key);
        if !known && !told.once.remove(&key) && !told.yes.contains(&key) {
            look.push((dev.clone(), path.clone(), key));
        }
    }
    if look.is_empty() {
        return false;
    }
    let looked = cx.background_executor().spawn(async move {
        let mut signed = vec![];
        for (dev, path, _) in &look {
            // One that can't be read is told by the change itself.
            signed.extend(inside::signed(dev, path).unwrap_or_default());
        }
        signed.dedup();
        (look, signed)
    });
    cx.spawn(async move |cx| {
        let (look, signed) = looked.await;
        let keys: Vec<_> = look.into_iter().map(|x| x.2).collect();
        cx.update(|cx| {
            let Some(one) = signed.first() else {
                cx.update_global::<Told, _>(|t, _| t.once.extend(keys));
                return go(cx);
            };
            let title = match signed.len() {
                1 => format!("“{}” is signed. Change it anyway?", basename(one)),
                n => format!("{n} archives here are signed. Change them anyway?"),
            };
            let go = RefCell::new(Some(go));
            Ask::new(
                title,
                "A change breaks the signature: an app may not install or run, and a package may \
                 be refused, until it's signed again. The archive is backed up first.",
                "Change anyway",
                move |_, cx| {
                    if let Some(go) = go.borrow_mut().take() {
                        let keys = keys.clone();
                        cx.update_global::<Told, _>(|t, _| t.yes.extend(keys));
                        go(cx);
                    }
                },
            )
            .icon(Icon::Lock)
            .show(cx);
        })
    })
    .detach();
    true
}
