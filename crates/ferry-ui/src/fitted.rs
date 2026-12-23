//! One line of text cut to the width it is given, with an ellipsis when it doesn't fit and its
//! tail (a file's extension) then drawn against the right edge, so the extensions of cut names
//! line up ("A very long na…   .pdf"). GPUI's own `truncate` cuts a text to the width it is first
//! measured at and keeps that, so in a flex row that shrinks it afterwards the text is clipped
//! instead; this cuts it when it is placed, at its real width.

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, Pixels,
    ShapedLine, SharedString, Style, Window, px,
};

pub struct Fitted {
    text: SharedString,
    /// How many bytes at the end are its tail, kept whole when the rest is cut.
    tail: usize,
    /// As wide as its text, when there's room, rather than all the room there is.
    hug: bool,
}

/// `text` on one line. When it doesn't fit, the text before its last `tail` bytes is cut short
/// with an ellipsis and the tail is drawn against the right edge.
pub fn fitted(text: impl Into<SharedString>, tail: usize) -> Fitted {
    let text = text.into();
    let tail = if text.is_char_boundary(text.len().saturating_sub(tail)) {
        tail.min(text.len())
    } else {
        0
    };
    Fitted {
        text,
        tail,
        hug: false,
    }
}

impl Fitted {
    /// As wide as the text when it fits, so what's beside it is free for something else.
    pub fn hug(mut self) -> Self {
        self.hug = true;
        self
    }
}

/// The lines as shaped for its bounds: the text (or its cut head), and the tail to put at the
/// right edge when it was cut.
pub struct Placed {
    line: ShapedLine,
    tail: Option<ShapedLine>,
    line_height: Pixels,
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
        // Hugging, its width is the text's: a width, not only a flex basis, as a row sized to
        // its content (the list's icon and name) asks its children for theirs, and a leaf
        // with an auto width has none, so the name got no room at all. It still shrinks (its
        // least width is 0) and is cut where it's placed.
        let (basis, width) = if self.hug {
            let runs = [style.to_run(self.text.len())];
            let w = window
                .text_system()
                .shape_line(self.text.clone(), font_size, &runs, None)
                .width
                .ceil();
            (gpui::Length::Auto, gpui::Length::Definite(w.into()))
        } else {
            (gpui::Length::Definite(px(0.).into()), gpui::Length::Auto)
        };
        let layout = Style {
            flex_grow: if self.hug { 0. } else { 1. },
            flex_shrink: 1.,
            flex_basis: basis,
            min_size: gpui::Size {
                width: px(0.).into(),
                height: gpui::Length::Auto,
            },
            size: gpui::Size {
                width,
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
        let shape = |text: SharedString, window: &mut Window| {
            let runs = [style.to_run(text.len())];
            window
                .text_system()
                .shape_line(text, font_size, &runs, None)
        };
        let whole = shape(self.text.clone(), window);
        if whole.width <= bounds.size.width {
            return Some(Placed {
                line: whole,
                tail: None,
                line_height,
            });
        }
        let at = self.text.len() - self.tail;
        let tail =
            (at < self.text.len()).then(|| shape(self.text[at..].to_string().into(), window));
        let room = bounds.size.width - tail.as_ref().map_or(px(0.), |t| t.width);
        let runs = [style.to_run(at)];
        let mut wrapper = cx.text_system().line_wrapper(style.font(), font_size);
        let (head, runs) = wrapper.truncate_line(
            self.text[..at].to_string().into(),
            room.max(px(0.)),
            "…",
            &runs,
            gpui::TruncateFrom::End,
        );
        let line = window
            .text_system()
            .shape_line(head, font_size, &runs, None);
        Some(Placed {
            line,
            tail,
            line_height,
        })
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
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                let _ = p.line.paint(
                    bounds.origin,
                    p.line_height,
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                if let Some(tail) = &p.tail {
                    let at = gpui::point(bounds.right() - tail.width, bounds.top());
                    let _ = tail.paint(at, p.line_height, gpui::TextAlign::Left, None, window, cx);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tail_is_kept_whole_or_not_at_all() {
        assert_eq!(fitted("report.pdf", 4).tail, 4);
        assert_eq!(fitted("pdf", 9).tail, 3);
        // Inside a character: no tail rather than a broken one.
        assert_eq!(fitted("tiếng", 3).tail, 0);
        assert_eq!(fitted("tiếng", 2).tail, 2);
        assert_eq!(fitted("", 3).tail, 0);
    }
}
