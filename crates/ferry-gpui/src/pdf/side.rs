//! The side panel's Info tab: the PDF's own details.

use super::*;

impl PdfView {
    /// The Info tab's rows, read when it's first shown.
    pub(super) fn want_info(&mut self, cx: &mut Context<Self>) {
        if self.info.is_some() {
            return;
        }
        self.info = Some(Err(String::new()));
        let src = self.src.clone();
        cx.spawn(async move |this, cx| {
            let info = cx
                .background_executor()
                .spawn(async move { src.doc().map(|d| pdf::info(&d)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.info = Some(info);
                cx.notify();
            });
        })
        .detach();
    }

    /// The Info tab: what the PDF says about itself.
    pub(super) fn info_list(&self, t: crate::theme::Theme) -> gpui::AnyElement {
        let note = |s: String| {
            div()
                .px_2()
                .text_xs()
                .text_color(t.subtle)
                .child(s)
                .into_any_element()
        };
        match &self.info {
            None => note(String::new()),
            Some(Err(e)) if e.is_empty() => note("Reading…".into()),
            Some(Err(e)) => note(format!("Couldn't read its info: {e}")),
            Some(Ok(i)) => {
                let mut col = div().px_2().flex().flex_col().gap_1().text_xs();
                for (k, v) in i.rows() {
                    col = col.child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_color(t.muted).child(k))
                            .child(div().text_color(t.text).child(v)),
                    );
                }
                if !i.attachments.is_empty() {
                    col = col.child(div().pt_2().text_color(t.muted).child("Attached files"));
                    for (name, size) in &i.attachments {
                        col = col.child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .child(div().flex_1().child(name.clone()))
                                .child(
                                    div()
                                        .text_color(t.subtle)
                                        .child(crate::folder::human_size(*size)),
                                ),
                        );
                    }
                }
                col.into_any_element()
            }
        }
    }
}
