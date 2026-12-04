//! The terminal under the files, and the row of files above it.

use super::*;

/// The least the files are given beside the preview, as `settings::preview_width` leaves them.
const FILES_MIN: f32 = 240.;

/// The terminal under the files: its height, as its top edge was dragged.
pub(super) const TERM: crate::split::Part = crate::split::Part {
    key: "terminal",
    from: crate::split::From::Bottom,
    min: 80.,
    rest: 120.,
};

impl Pane {
    /// Shows the terminal in the folder `path` on `src`, going there first when it's on another
    /// device: a sidebar folder's Open in terminal.
    pub fn terminal_at(
        &mut self,
        src: &str,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if src != self.src {
            self.go(src, path.clone(), cx);
        }
        if !self.term_on {
            self.toggle_terminal(&ToggleTerminal, window, cx);
        }
        if let Some((t, _, _)) = &self.term {
            t.update(cx, |t, cx| t.cd(&path, cx));
        }
    }

    /// Whether the terminal is shown.
    pub fn terminal_on(&self) -> bool {
        self.term_on
    }

    /// Shows or hides the terminal: the Developer view's.
    pub fn toggle_terminal_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_terminal(&ToggleTerminal, window, cx);
    }

    /// The terminal, when it's shown: 40% of the pane's height until its top edge is dragged.
    /// Whether the keyboard is in this pane's terminal: then the terminal, not the pane, is
    /// edged with the accent.
    pub fn term_focused(&self, window: &Window, cx: &App) -> bool {
        self.term
            .as_ref()
            .filter(|_| self.term_on)
            .is_some_and(|(t, ..)| t.focus_handle(cx).is_focused(window))
    }

    pub(super) fn term_strip(&self, cx: &App) -> Option<gpui::AnyElement> {
        let term = self.term.as_ref().filter(|_| self.term_on)?.0.clone();
        // A sheet of its own inside the pane's, inset from its edges.
        let strip = div().relative().flex_none().px_1p5().pb_1p5().child(term);
        let strip = match crate::split::dragged(TERM.key, cx) {
            Some(h) => strip.h(px(h)),
            None => strip.h(gpui::relative(0.4)),
        };
        Some(strip.child(crate::split::edge(&TERM)).into_any_element())
    }

    /// The files (in columns, the strip of them), with the preview on their right.
    pub(super) fn files_row(
        &self,
        files: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            // The files keep the room `preview_width` leaves them: the preview's width is shared
            // by the panes, so in a narrower pane (split) it gives way rather than hiding them.
            .child(
                div()
                    .flex_1()
                    .min_w(px(if self.view == View::Columns {
                        // The shown folder's column, whole.
                        super::strip::SHOWN_W
                    } else {
                        FILES_MIN
                    }))
                    .flex()
                    .flex_row()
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
            .when(self.preview_on, |d| {
                let wide = self.preview.read(cx).wide;
                let w = crate::settings::prefs(cx).preview_w;
                d.child(
                    div()
                        .relative()
                        .when(wide, |d| d.flex_1())
                        .when(!wide, |d| d.w(px(w)).flex_shrink())
                        .min_w_0()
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
