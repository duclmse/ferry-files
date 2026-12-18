//! Text that changes colour under the pointer.

use super::*;

/// Which of a view's elements the pointer is over, for text that changes colour under it.
/// A hover style can't do that: text is laid out, its colour with it, before GPUI knows where the
/// pointer is, so `.hover(|s| s.text_color(..))` never shows. The view keeps one of these, draws
/// the element in its hover colour while [`Hot::is`] it, and follows the pointer with
/// [`Hot::follow`] in the element's `on_hover`.
#[derive(Default)]
pub struct Hot(Option<ElementId>);

impl Hot {
    pub fn is(&self, id: &ElementId) -> bool {
        self.0.as_ref() == Some(id)
    }

    /// The pointer came onto (`on`) or left `id`; true when that changes what's drawn.
    pub fn follow(&mut self, id: ElementId, on: bool) -> bool {
        if on {
            let changed = self.0.as_ref() != Some(&id);
            self.0 = Some(id);
            changed
        } else if self.0.as_ref() == Some(&id) {
            self.0 = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Hot;
    use gpui::ElementId;

    #[test]
    fn follows_the_pointer_from_one_element_to_the_next() {
        let (a, b) = (ElementId::from("a"), ElementId::from("b"));
        let mut hot = Hot::default();
        assert!(hot.follow(a.clone(), true));
        assert!(
            !hot.follow(a.clone(), true),
            "already there: nothing to draw"
        );
        // Onto b before a's leaving arrives: a's late leave mustn't clear b.
        assert!(hot.follow(b.clone(), true));
        assert!(!hot.follow(a.clone(), false));
        assert!(hot.is(&b) && !hot.is(&a));
        assert!(hot.follow(b.clone(), false));
        assert!(!hot.is(&b));
    }
}
