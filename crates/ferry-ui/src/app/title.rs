//! The window's top when the tabs are in its title bar (Settings > General, macOS only): the
//! system draws only its three buttons, over the window's top left, and the empty parts there
//! move the window as a title bar does. GPUI makes a window with or without its title bar once,
//! as it opens, so this follows how the window was opened, not the setting as it is now.

use super::*;

/// The room the window's buttons take from its left edge.
const BUTTONS: f32 = 80.;
/// How far the first of them is from it, and how high they are.
const BUTTONS_X: f32 = 12.;
const BUTTON: f32 = 14.;

/// How high a side's row of tabs is, and the gap between it and the pane: as high as the tabs,
/// or the buttons beside them when those are higher, with 4 px between the tabs, which are in
/// its middle, and the pane.
pub(super) fn tab_row() -> (f32, f32) {
    let tab = crate::theme::size::row() - 2.;
    let high = tab.max(crate::theme::size::CTL_SM);
    (high, 4. - (high - tab) / 2.)
}

/// What's over the tabs: the frame's gap, or in Studio, which has none, as much of their own.
fn over(layout: Layout) -> f32 {
    match layout {
        Layout::Studio => 4.,
        _ => crate::theme::size::inset(),
    }
}

/// How high the window's top is: as far down as the panes start under a row of tabs.
fn high(layout: Layout) -> f32 {
    let (row, under) = tab_row();
    over(layout) + row + under
}

impl Ferry {
    /// How high the title bar's part of the window is, when the window has it: not in full
    /// screen, where the system takes its buttons away.
    pub(super) fn top(&self, window: &Window, cx: &gpui::App) -> Option<f32> {
        let layout = crate::settings::prefs_ref(cx).layout;
        (self.title_tabs && !window.is_fullscreen()).then(|| high(layout))
    }

    /// The room the first side's tabs leave for the window's buttons, past the activity bar:
    /// the sidebar, when shown, has them over it.
    pub(super) fn clear_of_buttons(&self, inset: f32) -> f32 {
        if self.sidebar_on {
            0.
        } else {
            BUTTONS - crate::theme::size::ACTIVITY - inset
        }
    }

    /// Puts the window's buttons in the middle of the row of tabs, when they aren't there.
    pub(super) fn place_buttons(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let layout = crate::settings::prefs_ref(cx).layout;
        let y = over(layout) + (tab_row().0 - BUTTON) / 2.;
        if !self.title_tabs || self.buttons_y == Some(y) {
            return;
        }
        self.buttons_y = Some(y);
        #[cfg(target_os = "macos")]
        window.defer(cx, move |window, _| {
            window.set_traffic_light_position(gpui::point(px(BUTTONS_X), px(y)))
        });
        #[cfg(not(target_os = "macos"))]
        let _ = (window, BUTTONS_X);
    }

    /// Has `d`, an empty part of the window's top, move the window when dragged, and do what
    /// the system has a double click on a title bar do.
    pub(super) fn grip(
        &self,
        d: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        d.on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, _| this.gripped = true),
        )
        // Only once it moves: a move begun by the press would take the second click.
        .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, window, _| {
            if std::mem::take(&mut this.gripped) && e.dragging() {
                window.start_window_move();
            }
        }))
        .on_click(|e, window, _| {
            if e.click_count() == 2 {
                window.titlebar_double_click();
            }
        })
    }

    /// An empty part of the window's top, `high` high.
    pub(super) fn top_strip(
        &self,
        id: &'static str,
        high: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let d = div().id(id).debug_selector(move || id.into());
        self.grip(d.flex_none().w_full().h(px(high)), cx)
    }
}
