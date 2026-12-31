//! The row of files with the preview beside it, and a script's log under them.

use super::*;

/// The least the files are given beside the preview, as `settings::preview_width` leaves them.
const FILES_MIN: f32 = 240.;
/// The least the preview is given: in a narrower room it isn't shown.
const PREVIEW_MIN: f32 = 240.;

/// The sheet a script's log is in, under the files.
pub(super) const SCRIPT_LOG: crate::split::Part = crate::split::Part {
    key: "script-log",
    from: crate::split::From::Bottom,
    min: 80.,
    rest: 120.,
};

impl Pane {
    /// Shows `run`, a script running, in a sheet at the bottom, in place of the one there.
    pub fn show_script_run(
        &mut self,
        run: Entity<crate::scripts::run::ScriptRun>,
        cx: &mut Context<Self>,
    ) {
        use crate::scripts::run::ScriptRunEvent;
        let sub = cx.subscribe(&run, |this, _, ev: &ScriptRunEvent, cx| match ev {
            ScriptRunEvent::Show { src, dir, list } => cx.emit(PaneEvent::ShowList {
                src: src.clone(),
                dir: dir.clone(),
                list: list.clone(),
            }),
            ScriptRunEvent::Close => {
                this.script_run = None;
                this.focus_next = true;
                cx.notify();
            }
            ScriptRunEvent::Changed { src, dir } => {
                // This pane lists its folder again when it's there or in a folder under it;
                // the others showing it, as after any change here.
                let root = dir.trim_end_matches('/');
                if this.src == *src
                    && (this.path == *dir || this.path.starts_with(&format!("{root}/")))
                {
                    this.load(cx);
                }
                cx.emit(PaneEvent::Changed {
                    src: src.clone(),
                    dir: dir.clone(),
                })
            }
        });
        self.script_run = Some((run, sub));
        cx.notify();
    }

    pub(super) fn script_running(&self, cx: &App) -> bool {
        self.script_run
            .as_ref()
            .is_some_and(|r| r.0.read(cx).running())
    }

    /// The script's log, when there's one: a third of the pane's height until its top edge is
    /// dragged.
    pub(super) fn script_strip(&self, cx: &App) -> Option<gpui::AnyElement> {
        let run = self.script_run.as_ref()?.0.clone();
        let strip = div().relative().flex_none().px_1p5().pb_1p5().child(run);
        let strip = match crate::split::dragged(SCRIPT_LOG.key, cx) {
            Some(h) => strip.h(px(h)),
            None => strip.h(gpui::relative(0.33)),
        };
        Some(
            strip
                .child(crate::split::edge(&SCRIPT_LOG))
                .into_any_element(),
        )
    }

    /// Runs `command`, typed in the path bar, in the terminal under this pane, in the folder shown.
    pub(super) fn run_command(&mut self, command: &str, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::OpenTerm {
            src: self.src.clone(),
            path: self.path.clone(),
            how: OpenTerm::Run(command.to_string()),
        });
    }

    /// The least the files are given: in columns, the shown folder's column, whole.
    fn files_min(&self) -> f32 {
        if self.view == View::Columns {
            super::strip::SHOWN_W
        } else {
            FILES_MIN
        }
    }

    /// The preview is on and drawn: it's left out, rather than squeezed, while the pane is too
    /// narrow for both it and the files.
    pub(super) fn preview_shown(&self) -> bool {
        self.preview_on && self.row_w.get() >= self.files_min() + PREVIEW_MIN
    }

    /// The files (in columns, the strip of them), with the preview on their right.
    pub(super) fn files_row(
        &self,
        files: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let files_min = self.files_min();
        let preview_shown = self.preview_shown();
        // Filling the pane: the files are kept, hidden, so they come back as they were.
        let max = preview_shown && self.preview.read(cx).max;
        let row_w = self.row_w.clone();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .child(
                gpui::canvas(
                    move |b, window, _| {
                        let now: f32 = b.size.width.into();
                        if (now - row_w.get()).abs() > 1.0 {
                            row_w.set(now);
                            // Drawn again next frame: `refresh` while drawing does nothing.
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            // The files keep the room `preview_width` leaves them: the preview's width is shared
            // by the panes, so in a narrower pane (split) it gives way down to `PREVIEW_MIN`,
            // and is left out below that, rather than hiding them.
            .child(
                div()
                    .flex_1()
                    .min_w(px(files_min))
                    .flex()
                    .flex_row()
                    .when(max, |d| d.hidden())
                    .child(files),
            )
            .on_drag_move(
                cx.listener(|_, e: &gpui::DragMoveEvent<PreviewEdge>, _, cx| {
                    let room = f32::from(e.bounds.size.width);
                    let w = f32::from(e.bounds.right() - e.event.position.x);
                    let mut p = crate::settings::prefs(cx);
                    p.preview_w = crate::settings::preview_width(w, room);
                    cx.set_global(p);
                    cx.notify();
                }),
            )
            .on_drop(cx.listener(|_, _: &PreviewEdge, _, cx| cx.emit(PaneEvent::Moved)))
            .when(preview_shown, |d| {
                let wide = self.preview.read(cx).wide || max;
                let w = crate::settings::prefs(cx).preview_w;
                d.child(
                    div()
                        .relative()
                        .when(wide, |d| d.flex_1())
                        .when(!wide, |d| d.w(px(w)).flex_shrink(1.))
                        .min_w(px(PREVIEW_MIN))
                        .overflow_hidden()
                        .child(self.preview.clone())
                        // Its left edge, dragged to make it wider or narrower.
                        .when(!wide, |d| {
                            d.child(
                                crate::split::with_tip(div().id("preview-edge"))
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left_0()
                                    .w(px(6.))
                                    .cursor_col_resize()
                                    .on_drag(PreviewEdge, |_, _, _, cx| cx.new(|_| gpui::Empty))
                                    .on_click(cx.listener(|_, ev: &gpui::ClickEvent, _, cx| {
                                        if ev.click_count() >= 2 {
                                            let mut p = crate::settings::prefs(cx);
                                            p.preview_w =
                                                crate::settings::Prefs::default().preview_w;
                                            cx.set_global(p);
                                            cx.emit(PaneEvent::Moved);
                                            cx.notify();
                                        }
                                    })),
                            )
                        }),
                )
            })
    }
}
