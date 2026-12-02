//! The Editor view (the Tauri app's `src/app/code.rs`): the pane's folder as a tree beside the
//! text files open in tabs. It's shown while a file is open; closing the last tab shows the
//! folder's files again.

use super::*;

/// How wide the tree is.
const TREE_W: f32 = 220.0;

/// Folders first, then by name.
fn tree_order(es: &[Entry]) -> Vec<Entry> {
    let mut es = es.to_vec();
    es.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    es
}

impl Pane {
    /// The file shown in the Editor view.
    pub(super) fn doc(&self) -> Option<&Entity<Editor>> {
        self.docs.get(self.doc_at).map(|(e, _)| e)
    }

    pub(super) fn show_doc(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.docs.len() {
            self.doc_at = i;
            self.focus_next = true;
            cx.notify();
        }
    }

    /// Closes tab `i`: with changes not saved, it's shown and says so, and closes when asked
    /// again (`Editor::leave`).
    fn close_doc(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(ed) = self.docs.get(i).map(|(e, _)| e.clone()) else {
            return;
        };
        if ed.read(cx).is_dirty() {
            self.show_doc(i, cx);
        }
        ed.update(cx, |e, cx| e.leave(cx));
    }

    /// Takes a closed file's tab away; with none left, the folder's files are shown again.
    pub(super) fn drop_doc(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(i) = self.docs.iter().position(|(e, _)| e == ed) else {
            return;
        };
        // Its subscription goes with it.
        drop(self.docs.remove(i));
        if self.doc_at > i || self.doc_at >= self.docs.len() {
            self.doc_at = self.doc_at.saturating_sub(1);
        }
        self.focus_next = true;
        cx.notify();
    }

    /// Opens or closes a folder of the tree, reading what's in it each time it's opened.
    fn toggle_code_dir(&mut self, path: String, cx: &mut Context<Self>) {
        if self.code_open.remove(&path).is_some() {
            cx.notify();
            return;
        }
        self.code_open.insert(path.clone(), None);
        let (dev, hidden) = (self.dev.clone(), self.hidden);
        cx.spawn(async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_executor()
                    .spawn(async move { folder::read_with(&dev, &path, hidden) })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                if !matches!(this.code_open.get(&path), Some(None)) {
                    return;
                }
                // One that can't be read shows nothing in it.
                this.code_open
                    .insert(path, Some(tree_order(&read.unwrap_or_default())));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The tree's rows, top to bottom: each item and how deep it is.
    fn code_rows(&self) -> Vec<(Entry, usize)> {
        fn add(
            out: &mut Vec<(Entry, usize)>,
            es: &[Entry],
            depth: usize,
            open: &HashMap<String, Option<Vec<Entry>>>,
        ) {
            for e in es {
                out.push((e.clone(), depth));
                if let Some(Some(kids)) = open.get(&e.path).filter(|_| e.dir) {
                    add(out, kids, depth + 1, open);
                }
            }
        }
        let mut out = vec![];
        add(&mut out, &tree_order(&self.all), 0, &self.code_open);
        out
    }

    pub(super) fn code_view(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let shown = self.doc().map(|e| e.read(cx).path.clone());
        let root = match self.path.as_str() {
            "/" => self.label.clone(),
            p => basename(p).to_string(),
        };
        let rows = self
            .code_rows()
            .into_iter()
            .enumerate()
            .map(|(i, (e, depth))| {
                let text = e.dir || Self::edits_as_text(&e.name);
                let open = self.code_open.contains_key(&e.path);
                let active = shown.as_deref() == Some(e.path.as_str());
                let path = e.path.clone();
                let tip: SharedString = if text {
                    e.path.clone().into()
                } else {
                    format!("{}\nNot a text file", e.path).into()
                };
                div()
                    .id(("code-row", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(24.))
                    .pl(px(6. + 14. * depth as f32))
                    .pr_2()
                    .rounded_md()
                    .text_sm()
                    .when(active, |d| d.bg(t.selected))
                    .when(!text, |d| d.text_color(t.disabled))
                    .when(text, |d| d.hover(|s| s.bg(t.hover)))
                    .child(div().size(px(16.)).flex_none().when(e.dir, |d| {
                        d.child(icon(
                            if open { Icon::ChevDown } else { Icon::Forward },
                            t.muted,
                        ))
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(e.name.clone()))
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                    .when(text, |d| {
                        let dir = e.dir;
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            if dir {
                                this.toggle_code_dir(path.clone(), cx);
                            } else {
                                this.open_editor(path.clone(), cx);
                            }
                        }))
                    })
            });
        let tree = div()
            .w(px(TREE_W))
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(t.line)
            .bg(t.side)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.muted)
                    .truncate()
                    .child(root),
            )
            .child(
                div()
                    .id("code-tree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_1()
                    .pb_2()
                    .children(rows),
            );
        let names: Vec<String> = self
            .docs
            .iter()
            .map(|(e, _)| e.read(cx).path.clone())
            .collect();
        let tabs = div()
            .id("code-tabs")
            .flex_none()
            .flex()
            .flex_row()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(t.line)
            .bg(t.side)
            .children(self.docs.iter().enumerate().map(|(i, (ed, _))| {
                let path = &names[i];
                let name = basename(path).to_string();
                // Its folder's name, when another tab's file has the same name.
                let clash = names.iter().filter(|p| basename(p) == name).count() > 1;
                let where_ = clash.then(|| basename(&dirname(path)).to_string());
                let dirty = ed.read(cx).is_dirty();
                let on = i == self.doc_at;
                let tip: SharedString = path.clone().into();
                div()
                    .id(("code-tab", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .pl_3()
                    .pr_1()
                    .h(px(32.))
                    .max_w(px(240.))
                    .border_r_1()
                    .border_color(t.line)
                    .text_sm()
                    .when(on, |d| d.bg(t.bg))
                    .when(!on, |d| d.text_color(t.muted).hover(|s| s.bg(t.hover)))
                    .child(div().min_w_0().truncate().child(name.clone()))
                    .children(where_.map(|w| div().text_xs().text_color(t.subtle).child(w)))
                    .when(dirty, |d| {
                        d.child(div().size(px(6.)).rounded_full().bg(t.text).flex_none())
                    })
                    .child(icon_button(
                        ("code-tab-close", i),
                        Icon::Close,
                        if dirty {
                            "Unsaved changes. Close…".to_string()
                        } else {
                            format!("Close {name}")
                        },
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_doc(i, cx)
                        }),
                    ))
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_doc(i, cx)))
                    // A middle click closes it.
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, _, cx| this.close_doc(i, cx)),
                    )
            }));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .child(tree)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(tabs)
                    .children(
                        self.doc()
                            .cloned()
                            .map(|ed| div().flex_1().min_h_0().child(ed)),
                    ),
            )
            .into_any_element()
    }
}
