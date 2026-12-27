//! Settings > General: Ferry as the app the computer opens folders with.

use super::*;
use ferry_core::platform::{self, Browser, FILE_MANAGER};

#[derive(Default)]
pub(super) struct Part {
    /// None until the system answered.
    now: Option<Browser>,
    /// Being changed.
    busy: bool,
}

/// The command that turns it on or off, for the palette.
pub(super) fn words(on: bool) -> String {
    if on {
        format!("Open folders in Ferry instead of {FILE_MANAGER}")
    } else {
        format!("Open folders in {FILE_MANAGER} again, not in Ferry")
    }
}

/// What stays as it was, which the system gives no app.
const KEPT: &str = if cfg!(target_os = "macos") {
    "Folders opened in other apps, and their Show in Finder, open in Ferry. The Dock, the desktop \
     and the Open and Save dialogs stay macOS's, and some apps always ask Finder. An app that's \
     open already may need to be opened again first."
} else if cfg!(windows) {
    "Folders and drives opened from the desktop, the Start menu and other programs open in Ferry. \
     The taskbar's File Explorer, Win+E, most programs' Show in folder and the Open and Save \
     dialogs stay Explorer's. Turn this off before you remove Ferry: Windows couldn't open \
     folders otherwise."
} else {
    "Folders opened in other apps open in Ferry. Most apps' Show in folder still opens the \
     desktop's own file manager."
};

impl SettingsView {
    pub(super) fn load_browser(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let now = cx
                .background_executor()
                .spawn(async { platform::default_browser() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.browser.now = Some(now);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn set_browser(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.browser.busy {
            return;
        }
        self.browser.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (done, now) = cx
                .background_executor()
                .spawn(async move {
                    let done = platform::set_default_browser(on);
                    (done, platform::default_browser())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.browser.busy = false;
                this.note = Some(match done {
                    Ok(()) if on == now.on => (
                        if on {
                            "Folders open in Ferry now.".into()
                        } else {
                            "Folders open as they did before.".into()
                        },
                        false,
                    ),
                    Ok(()) => ("The system didn't take the change.".into(), true),
                    Err(e) => (e, true),
                });
                this.browser.now = Some(now);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn browser_part(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let now = self.browser.now.clone().unwrap_or_default();
        // It can always be turned off.
        let why = now.cannot.filter(|_| !now.on);
        let can = self.browser.now.is_some() && why.is_none() && !self.browser.busy;
        let on = now.on;
        let label = SharedString::from(words(true));
        div()
            .id("default-browser")
            .check_named(label.clone(), on)
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .py_1()
            .child(crate::widgets::check_box(on, t))
            .child(label)
            .when(!can, |d| d.opacity(0.5))
            .when(can, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_browser(!on, cx)))
            })
            .tooltip(move |_, cx| {
                crate::widgets::Tip::view(why.clone().unwrap_or_else(|| KEPT.into()).into(), cx)
            })
    }
}
