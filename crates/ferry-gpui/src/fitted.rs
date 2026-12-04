//! One line of text cut to the width it is given, ending in a suffix when it doesn't fit
//! ("A very long na….pdf"). GPUI's own `truncate` cuts a text to the width it is first measured
//! at and keeps that, so in a flex row that shrinks it afterwards the text is clipped instead;
//! this cuts it when it is placed, at its real width.

use gpui::{
    px, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, ShapedLine, SharedString, Style, Window,
};

pub struct Fitted {
    text: SharedString,
    suffix: SharedString,
}

/// `text` on one line, cut short to fit and ended with `suffix` when it doesn't.
pub fn fitted(text: impl Into<SharedString>, suffix: impl Into<SharedString>) -> Fitted {
    Fitted {
        text: text.into(),
        suffix: suffix.into(),
    }
}

/// The line as shaped for its bounds.
pub struct Placed {
    line: ShapedLine,
    line_height: Pixels,
}

impl IntoElement for Fitted {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Fitted {
    type RequestLayoutState = ();
    type PrepaintState = Option<Placed>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // As wide as the room it's given (flex), one line high: the text is cut to that width.
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style
            .line_height
            .to_pixels(font_size.into(), window.rem_size());
        let layout = Style {
            flex_grow: 1.,
            flex_shrink: 1.,
            flex_basis: gpui::Length::Definite(px(0.).into()),
            min_size: gpui::Size {
                width: px(0.).into(),
                height: gpui::Length::Auto,
            },
            size: gpui::Size {
                width: gpui::Length::Auto,
                height: line_height.into(),
            },
            ..Default::default()
        };
        (window.request_layout(layout, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Placed> {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style
            .line_height
            .to_pixels(font_size.into(), window.rem_size());
        let mut runs = vec![style.to_run(self.text.len())];
        let text = cx
            .text_system()
            .line_wrapper(style.font(), font_size)
            .truncate_line(
                self.text.clone(),
                bounds.size.width,
                &self.suffix,
                &mut runs,
            );
        let line = window
            .text_system()
            .shape_line(text, font_size, &runs, None);
        Some(Placed { line, line_height })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        placed: &mut Option<Placed>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(p) = placed {
            let _ = p.line.paint(bounds.origin, p.line_height, window, cx);
        }
    }
}
