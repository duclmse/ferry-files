//! Syncing one folder into another: what it would do, from ferry-core's `transfer::compare_report`,
//! in one of three ways (copy what's missing, update what differs too, or mirror: remove what's
//! only in the target too), then Sync, which the window runs as a transfer (`transfer::run_sync`),
//! or Save, which keeps the pair in the sidebar to run again. The two panes show the folders with
//! their marks, each with its part of the sync under its address bar (`SyncSide`): over the folder
//! synced, what to do; over the one it's synced into, what that changes there. The window
//! (`app/compare.rs`) does what they ask.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button, icon_toggle, strong_icon_button, Tip};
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
/// Their icons.
pub const MODE_ICONS: [Icon; 3] = [Icon::Copy, Icon::Replace, Icon::Mirror];
/// A mirror removing more than this many items needs "remove" typed to run.
const MIRROR_TYPE_OVER: usize = 10;
/// A row of what a mirror removes, and how many rows show before they scroll.
const EXTRA_H: f32 = 20.;
const EXTRA_ROWS: usize = 6;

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
    /// The pair synced the other way, in the same way otherwise.
    pub fn swapped(self) -> Pair {
        Pair {
            from: self.to,
            from_dir: self.to_dir,
            to: self.from,
            to_dir: self.from_dir,
            mode: self.mode,
        }
    }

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
    /// Compare again, with both folders shown.
    Again,
    /// Sync the other way: the folder synced into is the one synced.
    Swap {
        mode: &'static str,
    },
    /// Hide the items that are the same in the panes, or show them.
    DiffOnly(bool),
    Run {
        mode: &'static str,
        remove: Vec<String>,
        /// Hidden files too, as when it was compared.
        hidden: bool,
    },
    Save {
        mode: &'static str,
    },
}

/// A sync of one pane's folder into the other's: what both panes' parts of it (`SyncSide`) show.
pub struct SyncBar {
    from: Place,
    to: Place,
    /// What syncing would do: None while the folders are compared.
    report: Option<CompareReport>,
    hidden: bool,
    /// Counts the comparisons asked for, so only the last one's report is taken.
    asked: u32,
    /// It's running.
    busy: bool,
    diff_only: bool,
    mode: usize,
    typed: Entity<TextField>,
    typed_text: String,
    extra_scroll: gpui::UniformListScrollHandle,
    _sub: Subscription,
}

impl EventEmitter<SyncEvent> for SyncBar {}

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

/// What syncing would do, in a few words for the toolbar.
fn summary(r: &CompareReport, mode: &str) -> String {
    let mut parts = vec![];
    if r.files > 0 {
        parts.push(format!(
            "Copy {} ({})",
            files(r.files),
            crate::folder::human_size(r.bytes)
        ));
    }
    if r.folders > 0 {
        let n = r.folders;
        parts.push(format!(
            "Make {n} {}",
            if n == 1 { "folder" } else { "folders" }
        ));
    }
    if mode != "copy" && r.changed > 0 {
        parts.push(format!("Replace {}", files(r.changed)));
    }
    if mode == "mirror" && !r.extra.is_empty() {
        parts.push(format!("Remove {}", r.extra.len()));
    }
    if parts.is_empty() {
        parts.push("Nothing to do".into());
    }
    // What's different and stays so.
    let left = r.differ.len()
        - if mode == "copy" {
            0
        } else {
            r.changed as usize
        }
        + if mode == "mirror" { 0 } else { r.extra.len() };
    if left > 0 {
        parts.push(format!("{left} left as they are"));
    }
    if r.same > 0 {
        parts.push(format!("{} already there", r.same));
    }
    parts.join(" · ")
}

impl SyncBar {
    pub fn new(from: Place, to: Place, mode: &str, cx: &mut Context<Self>) -> Self {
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
        SyncBar {
            from,
            to,
            report: None,
            hidden: false,
            asked: 0,
            busy: false,
            diff_only: false,
            mode: MODES.iter().position(|m| m.0 == mode).unwrap_or(0),
            typed,
            typed_text: String::new(),
            extra_scroll: Default::default(),
            _sub: sub,
        }
    }

    /// The folder synced, and the one it's synced into.
    pub fn places(&self) -> (Place, Place) {
        (self.from.clone(), self.to.clone())
    }

    pub fn diff_only(&self) -> bool {
        self.diff_only
    }

    pub fn set_diff_only(&mut self, on: bool, cx: &mut Context<Self>) {
        self.diff_only = on;
        cx.notify();
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn set_busy(&mut self, on: bool, cx: &mut Context<Self>) {
        self.busy = on;
        cx.notify();
    }

    /// Whether what it would do is known.
    pub fn compared(&self) -> bool {
        self.report.is_some()
    }

    /// The folders are being compared again: the number to give `waits_for` with the report.
    pub fn comparing(&mut self, cx: &mut Context<Self>) -> u32 {
        self.report = None;
        self.asked += 1;
        cx.notify();
        self.asked
    }

    pub fn waits_for(&self, asked: u32) -> bool {
        self.asked == asked && !self.busy
    }

    pub fn set_report(&mut self, report: CompareReport, hidden: bool, cx: &mut Context<Self>) {
        self.report = Some(report);
        self.hidden = hidden;
        // "remove" was typed for the items listed before.
        self.typed_text.clear();
        self.typed.update(cx, |f, cx| f.set_text("", cx));
        cx.notify();
    }

    fn mode(&self) -> &'static str {
        MODES[self.mode].0
    }

    /// What a mirror would remove; none in the other ways.
    fn removes(&self) -> &[String] {
        match &self.report {
            Some(r) if self.mode() == "mirror" => &r.extra,
            _ => &[],
        }
    }

    fn must_type(&self) -> bool {
        self.removes().len() > MIRROR_TYPE_OVER
    }

    fn ready(&self) -> bool {
        let Some(r) = self.report.as_ref().filter(|_| !self.busy) else {
            return false;
        };
        let go = r.files + r.folders > 0
            || (self.mode() != "copy" && r.changed > 0)
            || !self.removes().is_empty();
        go && (!self.must_type() || self.typed_text.trim().eq_ignore_ascii_case("remove"))
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        cx.emit(SyncEvent::Run {
            mode: self.mode(),
            remove: self.removes().to_vec(),
            hidden: self.hidden,
        });
    }

    /// What syncing would do, in whole sentences: the summary's tooltip.
    fn lines(&self, r: &CompareReport) -> Vec<String> {
        let m = self.mode();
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
                     up first.",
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

impl SyncBar {
    fn bar() -> gpui::Div {
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
    }

    /// Close, in both panes: either closes the sync.
    fn close_button(id: &'static str, cx: &mut Context<Self>) -> gpui::AnyElement {
        icon_button(
            id,
            Icon::Close,
            "Stop syncing these folders",
            true,
            theme(cx),
            cx.listener(|_, _, _, cx| cx.emit(SyncEvent::Close)),
        )
        .into_any_element()
    }

    /// Over the folder synced: into which, the way to do it, Sync, the other way round, and
    /// Save pair.
    fn source_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let (_, way, what) = MODES[self.mode];
        let place = |id: &'static str, p: &Place| {
            let full: gpui::SharedString = format!("{} on {}", p.1, p.2).into();
            div()
                .id(id)
                .min_w_0()
                .max_w(px(160.))
                .truncate()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(match basename(&p.1) {
                    "" => p.2.clone(),
                    name => name.to_string(),
                })
                .tooltip(move |_, cx| Tip::view(full.clone(), cx))
        };
        Self::bar()
            .child(icon(Icon::Compare, t.muted))
            .child("Sync")
            .child(place("sync-from", &self.from))
            .child(div().text_color(t.muted).child("into"))
            .child(place("sync-to", &self.to))
            .children(MODES.iter().enumerate().map(|(i, (_, name, what))| {
                div()
                    .debug_selector(|| format!("sync-mode-{i}"))
                    .child(icon_toggle(
                        ("sync-mode", i),
                        MODE_ICONS[i],
                        format!("{name}. {what}."),
                        self.mode == i,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.mode = i;
                            cx.notify();
                        }),
                    ))
            }))
            .child(div().flex_1())
            // Beside the button it frees; what's removed is listed in the other pane.
            .when(!self.busy && self.must_type(), |d| {
                d.child(format!(
                    "To remove {} items, type remove:",
                    self.removes().len()
                ))
                .child(div().w(px(140.)).child(self.typed.clone()))
            })
            .child(
                div()
                    .debug_selector(|| "sync-run".into())
                    .child(strong_icon_button(
                        "sync-run",
                        Icon::Play,
                        format!("Sync now. {way}: {}.", what.to_lowercase()),
                        self.ready(),
                        t,
                        cx.listener(|this, _, _, cx| this.run(cx)),
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "sync-swap".into())
                    .child(icon_button(
                        "sync-swap",
                        Icon::Swap,
                        "Swap: sync the other way",
                        !self.busy,
                        t,
                        cx.listener(|this, _, _, cx| {
                            cx.emit(SyncEvent::Swap { mode: this.mode() })
                        }),
                    )),
            )
            .child(icon_button(
                "sync-save",
                Icon::Star,
                "Save this pair in the sidebar",
                true,
                t,
                cx.listener(|this, _, _, cx| cx.emit(SyncEvent::Save { mode: this.mode() })),
            ))
            .child(Self::close_button("sync-close-from", cx))
            .into_any_element()
    }

    /// Over the folder synced into: what changes in it, and what a mirror removes from it.
    fn target_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let says: gpui::SharedString = match &self.report {
            _ if self.busy => "Syncing…".into(),
            None => "Comparing the two folders…".into(),
            Some(r) => summary(r, self.mode()).into(),
        };
        let tip: gpui::SharedString = match &self.report {
            Some(r) if !self.busy => {
                let mut lines = self.lines(r);
                lines.push(
                    "Files are the same when their sizes are. In the panes, blue: only here. \
                     Green: newer here. Orange: older here. Red: different. Faded: the same."
                        .into(),
                );
                lines.join("\n").into()
            }
            _ => says.clone(),
        };
        let removes = if self.busy { 0 } else { self.removes().len() };
        div()
            .flex()
            .flex_col()
            .child(
                Self::bar()
                    .child(
                        div()
                            .id("sync-says")
                            .min_w_0()
                            .text_color(t.muted)
                            .child(says)
                            .tooltip(move |_, cx| Tip::view(tip.clone(), cx)),
                    )
                    .child(div().flex_1())
                    .child(icon_toggle(
                        "sync-diff",
                        Icon::Filter,
                        "Differences only: hide the items that are the same on both sides",
                        self.diff_only,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.diff_only = !this.diff_only;
                            cx.emit(SyncEvent::DiffOnly(this.diff_only));
                            cx.notify();
                        }),
                    ))
                    .child(icon_button(
                        "sync-again",
                        Icon::Refresh,
                        "Show both folders and compare them again",
                        !self.busy && self.report.is_some(),
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(SyncEvent::Again)),
                    ))
                    .child(Self::close_button("sync-close-to", cx)),
            )
            // What a mirror removes, all of it, as the panes don't show what's in folders.
            .when(removes > 0, |d| {
                d.child(
                    div()
                        .px_2()
                        .py_1()
                        .border_t_1()
                        .border_color(t.line)
                        .child(format!(
                            "Removed from {} (files are backed up first):",
                            basename(&self.to.1)
                        )),
                )
                .child(
                    div()
                        .h(px(EXTRA_H * removes.min(EXTRA_ROWS) as f32))
                        .mb_1()
                        .flex()
                        .flex_col()
                        .text_color(t.danger)
                        .child(crate::scrollbar::uniform(
                            gpui::uniform_list(
                                "sync-extra",
                                removes,
                                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                    let hover = theme(cx).hover;
                                    let rows = this.removes().get(range).unwrap_or_default();
                                    rows.iter()
                                        .map(|x| {
                                            div()
                                                .h(px(EXTRA_H))
                                                .px_4()
                                                .truncate()
                                                .hover(move |s| s.bg(hover))
                                                .child(x.clone())
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(self.extra_scroll.clone())
                            .flex_1(),
                            Some(&self.extra_scroll),
                        )),
                )
            })
            .into_any_element()
    }
}

/// One pane's part of a sync, under its address bar.
pub struct SyncSide {
    bar: Entity<SyncBar>,
    /// The pane with the folder synced, not the one it's synced into.
    source: bool,
}

impl SyncSide {
    pub fn new(bar: Entity<SyncBar>, source: bool, cx: &mut Context<Self>) -> Self {
        cx.observe(&bar, |_, _, cx| cx.notify()).detach();
        SyncSide { bar, source }
    }
}

impl Render for SyncSide {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let source = self.source;
        div()
            .flex_none()
            .w_full()
            .border_b_1()
            .border_color(t.line)
            .text_sm()
            .text_color(t.text)
            .child(self.bar.update(cx, |bar, cx| {
                if source {
                    bar.source_bar(cx)
                } else {
                    bar.target_bar(cx)
                }
            }))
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

    fn report(extra: usize) -> CompareReport {
        CompareReport {
            files: 2,
            folders: 1,
            bytes: 10,
            differ: vec!["a".into(), "b".into()],
            changed: 1,
            changed_bytes: 5,
            extra: (0..extra).map(|i| format!("old/{i}")).collect(),
            same: 4,
        }
    }

    #[test]
    fn the_summary_says_what_each_way_does_and_leaves() {
        let r = report(3);
        let size = crate::folder::human_size(10);
        let copy = format!("Copy 2 files ({size}) · Make 1 folder");
        assert_eq!(
            summary(&r, "copy"),
            format!("{copy} · 5 left as they are · 4 already there")
        );
        assert_eq!(
            summary(&r, "update"),
            format!("{copy} · Replace 1 file · 4 left as they are · 4 already there")
        );
        assert_eq!(
            summary(&r, "mirror"),
            format!("{copy} · Replace 1 file · Remove 3 · 1 left as they are · 4 already there")
        );
        let none = CompareReport {
            files: 0,
            folders: 0,
            bytes: 0,
            differ: vec![],
            changed: 0,
            changed_bytes: 0,
            extra: vec![],
            same: 0,
        };
        assert_eq!(summary(&none, "mirror"), "Nothing to do");
    }

    /// The two panes' parts, side by side.
    struct Both([Entity<SyncSide>; 2]);

    impl Render for Both {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let side = |s: &Entity<SyncSide>| div().w(px(500.)).child(s.clone());
            div()
                .flex()
                .flex_row()
                .children(self.0.each_ref().map(side))
        }
    }

    /// A mirror that removes a lot runs only once "remove" is typed, for the list shown then.
    #[gpui::test]
    fn a_big_mirror_asks_for_remove_typed(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ))
        });
        let at = |d: &str| ("pc".to_string(), d.to_string(), "This Mac".to_string());
        let (both, cx) = cx.add_window_view(|_, cx| {
            let bar = cx.new(|cx| SyncBar::new(at("/from"), at("/to"), "copy", cx));
            Both([true, false].map(|source| cx.new(|cx| SyncSide::new(bar.clone(), source, cx))))
        });
        let bar = both.read_with(cx, |b, cx| b.0[0].read(cx).bar.clone());
        let ran = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let told = ran.clone();
        cx.update(|_, cx| {
            cx.subscribe(&bar, move |_, ev: &SyncEvent, _| {
                if let SyncEvent::Run { mode, remove, .. } = ev {
                    told.borrow_mut().push((*mode, remove.len()));
                }
            })
            .detach()
        });
        let press = |id: &'static str, cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            let b = cx.debug_bounds(id).expect(id);
            cx.simulate_click(b.center(), gpui::Modifiers::none());
            cx.run_until_parked();
        };
        // Nothing is known yet: nothing runs.
        press("sync-run", cx);
        assert!(ran.borrow().is_empty());
        bar.update(cx, |b, cx| b.set_report(report(11), false, cx));
        press("sync-run", cx);
        assert_eq!(*ran.borrow(), [("copy", 0)]);
        press("sync-mode-2", cx);
        press("sync-run", cx);
        assert_eq!(ran.borrow().len(), 1);
        let typed = bar.read_with(cx, |b, _| b.typed.clone());
        let write = |cx: &mut gpui::VisualTestContext| {
            typed.update(cx, |f, cx| f.set_text("remove", cx));
            bar.update(cx, |b, cx| {
                b.typed_text = "remove".into();
                cx.notify();
            });
        };
        write(cx);
        // Another list came: typed again for that one.
        bar.update(cx, |b, cx| b.set_report(report(12), false, cx));
        press("sync-run", cx);
        assert_eq!(ran.borrow().len(), 1);
        write(cx);
        press("sync-run", cx);
        assert_eq!(ran.borrow().last(), Some(&("mirror", 12)));
        // Not twice at once.
        bar.update(cx, |b, cx| b.set_busy(true, cx));
        press("sync-run", cx);
        assert_eq!(ran.borrow().len(), 2);
    }
}
