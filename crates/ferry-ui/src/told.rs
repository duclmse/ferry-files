//! What views tell, for the window's notifications: a view hands its note on with
//! `Teller::hand_on` as it's drawn, and the window shows it as a card at the bottom right and
//! keeps it in the list of notifications (`app/transfers.rs`).

use gpui::{App, EntityId, Global};

/// A note: its words and whether it's an error.
pub type Note = (String, bool);

/// What views told since the window last looked: who told it, the note (None: the work it
/// said was going on ended without a word) and where it was (a book's name, "Backups").
#[derive(Default)]
pub struct Told {
    pub queue: Vec<(EntityId, Option<Note>, String)>,
}

impl Global for Told {}

/// Whether a note says work is going on ("Saving…"): it stays till the next note.
pub fn working(note: &Note) -> bool {
    !note.1 && note.0.ends_with('…')
}

/// Hands a view's notes on, each once, so the same words told again are told again.
#[derive(Default)]
pub struct Teller {
    /// Work going on, still in the view's note, till another note follows it.
    working: Option<Note>,
}

impl Teller {
    /// Hands `note` on when it's new. Work going on stays in `note`; any other note is taken
    /// out of it, as the notifications have it now.
    pub fn hand_on(&mut self, from: EntityId, note: &mut Option<Note>, place: &str, cx: &mut App) {
        if *note == self.working {
            return;
        }
        let told = note.clone();
        if told.as_ref().is_some_and(working) {
            self.working = told.clone();
        } else {
            *note = None;
            self.working = None;
        }
        cx.default_global::<Told>()
            .queue
            .push((from, told, place.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn each_note_is_told_once_and_work_stays_till_the_next(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let id = EntityId::from(1u64);
            let mut teller = Teller::default();
            let mut note = Some(("Saving…".to_string(), false));
            teller.hand_on(id, &mut note, "Book", cx);
            // Drawn again: the work going on isn't told twice, and stays in the view's note.
            teller.hand_on(id, &mut note, "Book", cx);
            assert!(note.is_some());
            note = Some(("Saved.".into(), false));
            teller.hand_on(id, &mut note, "Book", cx);
            assert_eq!(note, None);
            teller.hand_on(id, &mut note, "Book", cx);
            // The same words again are told again.
            note = Some(("Saved.".into(), false));
            teller.hand_on(id, &mut note, "Book", cx);
            let told: Vec<_> = cx
                .global::<Told>()
                .queue
                .iter()
                .map(|t| t.1.clone())
                .collect();
            assert_eq!(
                told,
                vec![
                    Some(("Saving…".into(), false)),
                    Some(("Saved.".into(), false)),
                    Some(("Saved.".into(), false)),
                ]
            );
        });
    }
}
