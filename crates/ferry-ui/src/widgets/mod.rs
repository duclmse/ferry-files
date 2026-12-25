//! Small pieces every view uses: icons, icon buttons with a tooltip, word buttons, menus,
//! dialogs and empty states, drawn to the rules in `theme.rs`.

use crate::icons::Icon;
use crate::theme::{Theme, size, theme};
use gpui::{
    AnyView, App, ClickEvent, Context, ElementId, FontWeight, Rgba, SharedString, Window, div,
    prelude::*, px, svg,
};

mod buttons;
mod dialogs;
mod fields;
mod groups;
mod hot;
mod joined;
mod menus;
mod named;

pub use buttons::*;
pub use dialogs::*;
pub use fields::*;
pub use groups::*;
pub use hot::*;
pub use joined::*;
pub use menus::*;
pub use named::*;

pub fn icon(i: Icon, color: Rgba) -> impl IntoElement {
    sized_icon(i, 16., color)
}

/// An icon at one of the sizes the design uses: 12, 16, 20 or 32.
pub fn sized_icon(i: Icon, s: f32, color: Rgba) -> gpui::Svg {
    svg()
        .path(i.path())
        .size(px(s))
        .flex_none()
        .text_color(color)
}
