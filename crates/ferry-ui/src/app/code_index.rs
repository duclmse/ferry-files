//! Code folders in the window: a git project opening in the Editor is offered to Ferry Service
//! to index, and the folder menu's and Find in folder's "Index this folder".

use super::notes::row;
use super::*;
use crate::code_index::{self, Asked, name};
use crate::pane::View;
use gpui::EntityId;

/// What the window keeps for it.
#[derive(Default)]
pub(super) struct CodeOffers {
    /// The folder each tab last showed in the Editor.
    seen: HashMap<EntityId, String>,
    /// The projects offered, waiting for an answer: the git root, and whether its folder is
    /// watched already.
    pub(super) offers: Vec<(String, bool)>,
}

#[derive(Clone, Copy)]
enum Answer {
    Index,
    NotNow,
    Never,
}

impl Ferry {
    /// Looks at a tab that changed: a git project now in its Editor is offered, once.
    pub(super) fn code_look(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        let id = pane.entity_id();
        let p = pane.read(cx);
        let here = crate::settings::prefs_ref(cx).code_ask
            && p.view == View::Code
            && p.src == "pc"
            && !ferry_core::inside::is_inside(&p.path);
        if !here {
            self.code.seen.remove(&id);
            return;
        }
        if self.code.seen.get(&id) == Some(&p.path) {
            return;
        }
        let dir = p.path.clone();
        self.code.seen.insert(id, dir.clone());
        let api = code_index::api(cx);
        cx.spawn(async move |this, cx| {
            let root = async move { ferry_core::git::repo_of(&dir) };
            let Some(root) = cx.background_executor().spawn(root).await else {
                return;
            };
            // Looked at by one window at a time, and offered by one.
            let new = cx.update(|cx| {
                !crate::settings::prefs_ref(cx).code_asked.contains(&root)
                    && cx.default_global::<Asked>().0.insert(root.clone())
            });
            if !new {
                return;
            }
            let r = root.clone();
            let of = cx.background_executor().spawn(async move { api.of(&r) });
            let of = of.await;
            match of {
                Some(of) if of.folder.is_none() => {
                    let _ = this.update(cx, |this, cx| {
                        this.code.offers.push((root, of.watched));
                        cx.notify();
                    });
                }
                // Indexed already, or no fsd to ask: it may be asked about another time.
                _ => cx.update(|cx| {
                    cx.default_global::<Asked>().0.remove(&root);
                }),
            }
        })
        .detach();
    }

    fn answer_offer(&mut self, root: String, answer: Answer, cx: &mut Context<Self>) {
        let watched = self.code.offers.iter().find(|o| o.0 == root).map(|o| o.1);
        let mut p = crate::settings::prefs(cx);
        match answer {
            Answer::Never => {
                p.code_ask = false;
                self.code.offers.clear();
            }
            Answer::NotNow => {
                p.code_asked.insert(root.clone());
                self.code.offers.retain(|o| o.0 != root);
            }
            // Remembered once it's added: one that failed is offered again in a later run.
            Answer::Index => self.code.offers.retain(|o| o.0 != root),
        }
        cx.set_global(p);
        self.remember(cx);
        if let (Answer::Index, Some(watched)) = (answer, watched) {
            code_index::add(root, !watched, Self::code_told, cx);
        }
        cx.notify();
    }

    fn code_told(&mut self, said: (String, bool), cx: &mut Context<Self>) {
        self.note = Some(said);
        // Adding or stopping one notes that it isn't to be offered again.
        self.remember(cx);
        cx.notify();
    }

    /// "Index code in this folder", from a menu or Find in folder.
    pub(super) fn index_code(&mut self, dir: String, cx: &mut Context<Self>) {
        self.code.offers.retain(|o| o.0 != dir);
        code_index::index(dir, Self::code_told, cx);
    }

    pub(super) fn stop_indexing_code(&mut self, folder: String, cx: &mut Context<Self>) {
        code_index::ask_stop(folder, Self::code_told, cx);
    }

    /// The offers waiting for an answer, for the notifications.
    pub(super) fn code_rows(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme(cx);
        if !crate::settings::prefs_ref(cx).code_ask {
            return vec![];
        }
        self.code
            .offers
            .iter()
            .enumerate()
            .map(|(k, (root, watched))| {
                let mut words = format!(
                    "Index the code in {}, so searches in it are faster?",
                    name(root)
                );
                if !watched {
                    words.push_str(" Ferry Service will watch the folder too.");
                }
                let button = |id: &'static str,
                              label: &'static str,
                              answer,
                              strong,
                              cx: &mut Context<Self>| {
                    let root = root.clone();
                    word_button(
                        id,
                        None,
                        label,
                        strong,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.answer_offer(root.clone(), answer, cx)
                        }),
                    )
                    .into_any_element()
                };
                row(t)
                    .id(("code-offer", k))
                    .role(gpui::Role::Status)
                    .aria_label(words.clone())
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(words)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_1p5()
                            .child(button("code-index", "Index", Answer::Index, true, cx))
                            .child(button("code-not-now", "Not now", Answer::NotNow, false, cx))
                            .child(button("code-never", "Never ask", Answer::Never, false, cx)),
                    )
                    .into_any_element()
            })
            .collect()
    }
}
