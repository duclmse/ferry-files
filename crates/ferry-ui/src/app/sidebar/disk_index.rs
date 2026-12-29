//! "Index this disk" in a disk's menu: having Ferry Service index it, or stop.

use super::*;
use ferry_core::device::basename;
use ferry_core::fsd::disks::{self, DiskIndex, DiskRefused};

impl Ferry {
    /// Asks fsd how it has the disk at `path`, for the menu being opened. Nothing for what isn't
    /// one of the computer's other disks.
    pub(super) fn ask_place_disk(&mut self, src: &str, path: &str, cx: &mut Context<Self>) {
        self.place_disk = None;
        if src != "pc" || path == "/" || !self.devices.drives.iter().any(|(_, p)| p == path) {
            return;
        }
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let ask = async move { disks::disk_index(&p) };
            let how = cx.background_executor().spawn(ask).await;
            let _ = this.update(cx, |this, cx| {
                // Another folder's menu may be open by now.
                if this.place_menu.as_ref().is_some_and(|m| m.3 == path) {
                    this.place_disk = how.map(|h| (path, h));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The menu's item for the disk at `path`: its icon, its words and whether it stops.
    pub(super) fn place_disk_item(&self, path: &str) -> Option<(Icon, &'static str, bool)> {
        let (_, how) = self.place_disk.as_ref().filter(|(p, _)| p == path)?;
        match how {
            DiskIndex::Out => Some((Icon::Search, "Index this disk", false)),
            DiskIndex::In => Some((Icon::Search, "Stop indexing this disk…", true)),
            DiskIndex::Within => None,
        }
    }

    pub(super) fn index_disk(&mut self, path: String, cx: &mut Context<Self>) {
        let name = basename(&path).to_string();
        self.note = Some((
            if cfg!(target_os = "macos") {
                format!("Adding {name}. If macOS asks, allow Ferry Service to open it.")
            } else {
                format!("Adding {name}…")
            },
            false,
        ));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ask = async move { disks::index_disk(&path) };
            let done = cx.background_executor().spawn(ask).await;
            let _ = this.update(cx, |this, cx| {
                this.note = match done {
                    Ok(()) => Some((
                        format!("Ferry Service is indexing {name}. Searches find its files soon."),
                        false,
                    )),
                    Err(DiskRefused::Other(e)) => {
                        Some((format!("Couldn't index {name}: {e}"), true))
                    }
                    Err(DiskRefused::KeptOut) => {
                        ask_let_in(&name, cx);
                        None
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks whether the disk's files should leave the searches too, then has fsd stop.
    pub(in crate::app) fn ask_leave_disk(&mut self, path: String, cx: &mut Context<Self>) {
        let name = basename(&path).to_string();
        let act = |forget: bool| {
            let (me, path) = (cx.entity().downgrade(), path.clone());
            move |_: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |this, cx| this.leave_disk(path.clone(), forget, cx));
            }
        };
        crate::ask::Ask::new(
            format!("Stop indexing {name}?"),
            "Its files can stay in searches as they are now, without later changes, or be taken \
             out. Nothing on the disk is changed.",
            "Keep in searches",
            act(false),
        )
        .or("Take out of searches", act(true))
        .icon(Icon::Search)
        .show(cx);
    }

    fn leave_disk(&mut self, path: String, forget: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let name = basename(&path).to_string();
            let ask = async move { disks::leave_disk(&path, forget) };
            let done = cx.background_executor().spawn(ask).await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match done {
                    Ok(()) => (format!("Ferry Service stopped indexing {name}."), false),
                    Err(e) => (format!("Couldn't stop indexing {name}: {e}"), true),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

/// macOS said no, now or before: it doesn't ask twice, so only System Settings can change it.
fn ask_let_in(name: &str, cx: &mut Context<Ferry>) {
    let me = cx.entity().downgrade();
    crate::ask::Ask::new(
        format!("macOS keeps Ferry Service out of {name}"),
        "In System Settings > Privacy & Security > Files & Folders, turn on Removable Volumes \
         for Ferry Service (ferry-fsd), then choose Index this disk again.",
        "Open System Settings",
        move |_, cx| {
            if let Err(e) = ferry_core::platform::open_files_and_folders() {
                let _ = me.update(cx, |this, cx| {
                    this.note = Some((e, true));
                    cx.notify();
                });
            }
        },
    )
    .icon(Icon::Search)
    .show(cx);
}
