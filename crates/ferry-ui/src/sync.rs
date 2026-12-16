//! Syncing one folder into another: what it would do, from ferry-core's `transfer::compare_report`,
//! in one of three ways (copy what's missing, update what differs too, or mirror: remove what's
//! only in the target too), then Sync, which the window runs as a transfer (`transfer::run_sync`),
//! or Save, which keeps the pair in the sidebar to run again.

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::device::basename;
use ferry_core::transfer::{CompareReport, SyncMode};
use gpui::{div, prelude::*, px, Context, Entity, EventEmitter, Subscription, Window};
use serde::{Deserialize, Serialize};

/// The ways to sync: value (as saved), name, and what it does.
pub const MODES: [(&str, &str, &str); 3] = [
    ("copy", "Copy missing", "Only copy what's missing"),
    ("update", "Update", "Also replace files that differ"),
    ("mirror", "Mirror", "Also remove what's only in the target"),
];
/// A mirror removing more than this many items needs "remove" typed to run.
const MIRROR_TYPE_OVER: usize = 10;

pub fn mode_of(m: &str) -> SyncMode {
    match m {
        "update" => SyncMode::Update,
        "mirror" => SyncMode::Mirror,
        _ => SyncMode::Copy,
    }
}

/// A folder: (device id, folder, the device's name).
pub type Place = (String, String, String);

/// A sync kept in the sidebar. Devices are kept by kind and serial number (`Device::key`), as a
/// phone gets a new id each time it's connected; ones kept before that, by kind and name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pair {
    pub from: String,
    pub from_dir: String,
    pub to: String,
    pub to_dir: String,
    pub mode: String,
}

impl Pair {
    /// Keeps the pair's devices by their keys (serial numbers) when it's of these folders and has
    /// them by name. Each side is (name, key, folder).
    pub fn by_serial(&mut self, from: (&str, &str, &str), to: (&str, &str, &str)) {
        let is = |kept: &str, dir: &str, d: (&str, &str, &str)| {
            (kept == d.0 || kept == d.1) && dir == d.2
        };
        if is(&self.from, &self.from_dir, from) && is(&self.to, &self.to_dir, to) {
            self.from = from.1.to_string();
            self.to = to.1.to_string();
        }
    }
}

pub enum SyncEvent {
    Close,
    Run {
        from: Place,
        to: Place,
        mode: &'static str,
        remove: Vec<String>,
    },
    Save {
        from: Place,
        to: Place,
        mode: &'static str,
    },
}

pub struct SyncView {
    from: Place,
    to: Place,
    report: CompareReport,
    mode: usize,
    typed: Entity<TextField>,
    typed_text: String,
    _sub: Subscription,
}

impl EventEmitter<SyncEvent> for SyncView {}

fn files(n: u32) -> String {
    format!("{n} {}", if n == 1 { "file" } else { "files" })
}

fn list(what: &str, v: &[String]) -> String {
    let mut s = v.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
    if v.len() > 4 {
        s.push_str(&format!(", and {} more", v.len() - 4));
    }
    format!("{} {what}: {s}.", v.len())
}

impl SyncView {
    pub fn new(
        from: Place,
        to: Place,
        report: CompareReport,
        mode: &str,
        cx: &mut Context<Self>,
    ) -> Self {
        let typed = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Type remove");
            f
        });
        let sub = cx.subscribe(&typed, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Changed(t) => {
                this.typed_text = t.clone();
                cx.notify();
            }
            FieldEvent::Submit(_) => this.run(cx),
            FieldEvent::Cancel => {}
        });
        SyncView {
            from,
            to,
            report,
            mode: MODES.iter().position(|m| m.0 == mode).unwrap_or(0),
            typed,
            typed_text: String::new(),
            _sub: sub,
        }
    }

    fn mode(&self) -> &'static str {
        MODES[self.mode].0
    }

    fn removing(&self) -> bool {
        self.mode() == "mirror" && !self.report.extra.is_empty()
    }

    fn must_type(&self) -> bool {
        self.removing() && self.report.extra.len() > MIRROR_TYPE_OVER
    }

    /// Whether there's anything to do.
    fn go(&self) -> bool {
        let (r, m) = (&self.report, self.mode());
        r.files + r.folders > 0 || (m != "copy" && r.changed > 0) || self.removing()
    }

    fn ready(&self) -> bool {
        self.go() && (!self.must_type() || self.typed_text.trim().eq_ignore_ascii_case("remove"))
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        cx.emit(SyncEvent::Run {
            from: self.from.clone(),
            to: self.to.clone(),
            mode: self.mode(),
            remove: if self.removing() {
                self.report.extra.clone()
            } else {
                vec![]
            },
        });
    }

    fn lines(&self) -> Vec<String> {
        let (r, m) = (&self.report, self.mode());
        let (from, to) = (&self.from, &self.to);
        let human = crate::folder::human_size;
        let copy = r.files + r.folders > 0;
        let replace = m != "copy" && r.changed > 0;
        let mut lines = vec![];
        if copy {
            lines.push(format!(
                "Copy {} ({}){} from {} into {} on {}.",
                files(r.files),
                human(r.bytes),
                if r.folders > 0 {
                    format!(
                        " and {} {}",
                        r.folders,
                        if r.folders == 1 { "folder" } else { "folders" }
                    )
                } else {
                    String::new()
                },
                basename(&from.1),
                to.1,
                to.2
            ));
        }
        if replace {
            lines.push(format!(
                "Replace {} that differ ({}). The ones there now are backed up.",
                files(r.changed),
                human(r.changed_bytes)
            ));
        }
        if !(copy || replace || (m == "mirror" && !r.extra.is_empty())) {
            lines.push(format!(
                "Nothing to do: {} already has what's in {}.",
                to.1,
                basename(&from.1)
            ));
        }
        if r.same > 0 {
            lines.push(format!("{} already there.", r.same));
        }
        let kept = r.differ.len() - if m == "copy" { 0 } else { r.changed as usize };
        if m == "copy" && kept > 0 {
            lines.push(format!(
                "{} Left as they are.",
                list("differ in size", &r.differ)
            ));
        } else if kept > 0 {
            lines.push(format!(
                "{kept} {} a file on one side and a folder on the other. Left as {}.",
                if kept == 1 { "is" } else { "are" },
                if kept == 1 { "it is" } else { "they are" }
            ));
        }
        if !r.extra.is_empty() {
            if m == "mirror" {
                lines.push(format!(
                    "Remove {} only in {} (folders with everything in them). Files are backed \
                     up first:",
                    r.extra.len(),
                    to.1
                ));
            } else {
                lines.push(format!(
                    "{} Left as they are.",
                    list("only in the other folder", &r.extra)
                ));
            }
        }
        lines
    }
}

impl Render for SyncView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let removing = self.removing();
        let label = match self.mode() {
            "update" => "Update",
            "mirror" => "Mirror",
            _ => "Copy",
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::Copy, t.muted))
                    .child(div().text_base().child("Sync"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(t.muted)
                            .child(format!(
                                "{} on {} into {} on {}",
                                self.from.1, self.from.2, self.to.1, self.to.2
                            )),
                    )
                    .child(icon_button(
                        "sync-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(SyncEvent::Close)),
                    )),
            )
            .child(
                div()
                    .id("sync-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().flex().flex_row().flex_wrap().gap_1().children(
                        MODES.iter().enumerate().map(|(i, (_, name, what))| {
                            let on = self.mode == i;
                            div()
                                .id(("sync-mode", i))
                                .px_2()
                                .h(px(24.))
                                .flex()
                                .items_center()
                                .rounded(crate::theme::size::r6())
                                .border_1()
                                .border_color(if on { t.accent } else { t.line_strong })
                                .when(on, |d| d.bg(t.selected))
                                .child(format!("{name}: {}", what.to_lowercase()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mode = i;
                                    cx.notify();
                                }))
                        }),
                    ))
                    .children(self.lines().into_iter().map(|l| div().child(l)))
                    .when(removing, |d| {
                        d.child(
                            div()
                                .pl_4()
                                .flex()
                                .flex_col()
                                .text_color(t.danger)
                                .children(self.report.extra.iter().map(|x| div().child(x.clone()))),
                        )
                    })
                    .when(self.must_type(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(format!(
                                    "To remove {} items, type remove:",
                                    self.report.extra.len()
                                ))
                                .child(div().w(px(160.)).child(self.typed.clone())),
                        )
                    })
                    .child(
                        div()
                            .pt_2()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(word_button(
                                "sync-run",
                                Some(Icon::Copy),
                                label,
                                self.ready(),
                                t,
                                cx.listener(|this, _, _, cx| this.run(cx)),
                            ))
                            .child(word_button(
                                "sync-save",
                                Some(Icon::Star),
                                "Save",
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    cx.emit(SyncEvent::Save {
                                        from: this.from.clone(),
                                        to: this.to.clone(),
                                        mode: this.mode(),
                                    })
                                }),
                            ))
                            .child(word_button(
                                "sync-cancel",
                                None,
                                "Cancel",
                                false,
                                t,
                                cx.listener(|_, _, _, cx| cx.emit(SyncEvent::Close)),
                            )),
                    )
                    .scrollbars(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pair_kept_by_name_is_kept_by_serial_once_run() {
        let old = Pair {
            from: "adb:Pixel 7".into(),
            from_dir: "/sdcard/DCIM".into(),
            to: "pc".into(),
            to_dir: "/Photos".into(),
            mode: "copy".into(),
        };
        let phone = ("adb:Pixel 7", "adb:AAA", "/sdcard/DCIM");
        let pc = ("pc", "pc", "/Photos");
        let mut p = old.clone();
        p.by_serial(phone, pc);
        assert_eq!((p.from.as_str(), p.to.as_str()), ("adb:AAA", "pc"));
        // Another phone of that name isn't it any more.
        let kept = p.clone();
        p.by_serial(("adb:Pixel 7", "adb:BBB", "/sdcard/DCIM"), pc);
        assert_eq!(p, kept);
        // Nor is a pair of other folders changed.
        let mut p = old.clone();
        p.by_serial(("adb:Pixel 7", "adb:AAA", "/sdcard/Music"), pc);
        assert_eq!(p, old);
    }
}
