//! What a screen reader is told of a thing that's drawn by hand: what it is, its name, whether
//! it's on. GPUI lists an element for it only when it has an id and a role, so a clickable `div`
//! without one of these isn't there at all for someone who can't see it.

use super::*;
use gpui::{Role, Toggled};

/// Names for what takes a click or shows a state. An element that can't be used now needs no
/// more: without `on_click` the reader is offered no press.
pub trait Named: StatefulInteractiveElement + Sized {
    /// Gone to with the keyboard, with a ring round it, while buttons can be (`crate::reach`).
    fn reached(self) -> Self {
        let Some(ring) = crate::reach::ring() else {
            return self;
        };
        self.key_context(crate::reach::CONTEXT)
            .tab_index(0)
            .focus(move |s| {
                let mut ring = gpui::BoxShadow::new(px(0.), px(0.), ring.into());
                ring.spread_radius = px(2.);
                s.shadow(vec![ring])
            })
    }

    fn named(self, role: Role, label: impl Into<SharedString>) -> Self {
        self.role(role).aria_label(label)
    }

    /// A button; an icon's name is its tooltip.
    fn button_named(self, label: impl Into<SharedString>) -> Self {
        self.named(Role::Button, label).reached()
    }

    /// A button that stays on or off.
    fn toggle_named(self, label: impl Into<SharedString>, on: bool) -> Self {
        self.button_named(label).aria_toggled(on.into())
    }

    /// A row with a [`check_box`]: the row takes the click, so it's what's checked.
    fn check_named(self, label: impl Into<SharedString>, on: bool) -> Self {
        self.named(Role::CheckBox, label)
            .reached()
            .aria_toggled(on.into())
    }

    /// [`Named::check_named`] for a row that can be checked in part (`None`).
    fn check_partly_named(self, label: impl Into<SharedString>, on: Option<bool>) -> Self {
        self.named(Role::CheckBox, label)
            .reached()
            .aria_toggled(on.map_or(Toggled::Mixed, Toggled::from))
    }

    /// A button that shows and hides what's under it.
    fn fold_named(self, label: impl Into<SharedString>, open: bool) -> Self {
        self.button_named(label).aria_expanded(open)
    }
}

impl<E: StatefulInteractiveElement> Named for E {}
