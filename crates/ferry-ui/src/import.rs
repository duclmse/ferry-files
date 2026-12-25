//! The Import photos panel: copies (or moves) the photos and videos under a folder into folders by
//! the date each was taken. The window runs it as a transfer, with ferry-core's
//! `import::run_import`.

use crate::icons::Icon;
use crate::theme::theme;
use crate::widgets::Named as _;
use crate::widgets::{check_box, icon, icon_button, word_button};
use gpui::{Context, EventEmitter, Window, div, prelude::*, px};

/// Folder patterns: value (as `run_import` takes it) and an example.
pub const PATTERNS: [(&str, &str); 4] = [
    ("y/m", "2024/05"),
    ("ymd", "2024-05-14"),
    ("y/ymd", "2024/2024-05-14"),
    ("none", "All in one folder"),
];

/// A folder: (device id, folder, the device's name).
pub type Place = (String, String, String);

pub enum ImportEvent {
    Close,
    Start {
        from: Place,
        to: Place,
        pattern: &'static str,
        moving: bool,
    },
}

pub struct ImportView {
    from: Place,
    targets: Vec<Place>,
    target: usize,
    pattern: usize,
    moving: bool,
}

impl EventEmitter<ImportEvent> for ImportView {}

impl ImportView {
    pub fn new(from: Place, targets: Vec<Place>, pattern: &str) -> Self {
        ImportView {
            from,
            targets,
            target: 0,
            pattern: PATTERNS.iter().position(|p| p.0 == pattern).unwrap_or(0),
            moving: false,
        }
    }
}

impl Render for ImportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let phone = self.from.0 != "pc";
        let (_, dir, _) = &self.targets[self.target];
        let sub = match PATTERNS[self.pattern] {
            ("none", _) => String::new(),
            (_, x) => format!("/{x}"),
        };
        let example = format!(
            "For example {}{sub}/IMG_0001.jpg",
            dir.trim_end_matches('/')
        );
        let choice = |id: (&'static str, usize), on: bool, words: String| {
            div()
                .id(id)
                .named(gpui::Role::RadioButton, words.clone())
                .reached()
                .aria_toggled(on.into())
                .px_2()
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(crate::theme::size::r6())
                .border_1()
                .border_color(if on { t.accent } else { t.line_strong })
                .when(on, |d| d.bg(t.selected))
                .child(words)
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
                    .child(icon(Icon::ArrowDown, t.muted))
                    .child(div().text_base().child("Import photos"))
                    .child(div().flex_1())
                    .child(icon_button(
                        "import-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(ImportEvent::Close)),
                    )),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_color(t.muted).child(format!(
                        "Photos and videos in {} on {} and its folders, by date taken. Ones \
                         imported before (same name and size) are left out.",
                        self.from.1, self.from.2
                    )))
                    .child(div().pt_2().child("Into"))
                    .child(div().flex().flex_row().flex_wrap().gap_1().children(
                        self.targets.iter().enumerate().map(|(i, (_, d, l))| {
                            choice(("import-to", i), self.target == i, format!("{d} on {l}"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.target = i;
                                    cx.notify();
                                }))
                        }),
                    ))
                    .child(div().pt_2().child("Folders"))
                    .child(div().flex().flex_row().flex_wrap().gap_1().children(
                        PATTERNS.iter().enumerate().map(|(i, (_, l))| {
                            choice(("import-pattern", i), self.pattern == i, l.to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pattern = i;
                                    cx.notify();
                                }))
                        }),
                    ))
                    .child(div().text_xs().text_color(t.muted).child(example))
                    .child(
                        div()
                            .id("import-move")
                            .check_named(
                                if phone {
                                    "Remove them from the phone once imported"
                                } else {
                                    "Remove them once imported"
                                },
                                self.moving,
                            )
                            .pt_2()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(check_box(self.moving, t))
                            .child(if phone {
                                "Remove them from the phone once imported"
                            } else {
                                "Remove the originals once imported"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.moving = !this.moving;
                                cx.notify();
                            })),
                    )
                    .when(self.moving, |d| {
                        d.child(div().text_xs().text_color(t.muted).child(format!(
                            "The originals are backed up on {} first. Ones found imported \
                             before are kept.",
                            ferry_core::platform::COMPUTER
                        )))
                    })
                    .child(
                        div()
                            .pt_2()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(word_button(
                                "import-cancel",
                                None,
                                "Cancel",
                                false,
                                t,
                                cx.listener(|_, _, _, cx| cx.emit(ImportEvent::Close)),
                            ))
                            .child(word_button(
                                "import-start",
                                Some(Icon::ArrowDown),
                                if self.moving {
                                    "Import and remove"
                                } else {
                                    "Import"
                                },
                                true,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    cx.emit(ImportEvent::Start {
                                        from: this.from.clone(),
                                        to: this.targets[this.target].clone(),
                                        pattern: PATTERNS[this.pattern].0,
                                        moving: this.moving,
                                    })
                                }),
                            )),
                    ),
            )
    }
}
