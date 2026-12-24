//! Settings > Formatters: the commands Format runs for the user's own languages, or in place of
//! Ferry's choice for one it knows.

use super::*;
use crate::text_field::{FieldEvent, TextField};
use ferry_core::code::Formatter;
use gpui::{Entity, Subscription};

struct Row {
    id: u64,
    files: Entity<TextField>,
    command: Entity<TextField>,
    /// What's wrong with it, as last checked, and the check's count: an older one is dropped.
    wrong: Option<String>,
    checks: u64,
    _subs: [Subscription; 2],
}

/// The page's rows, made when it's first shown.
#[derive(Default)]
pub(super) struct Rows {
    rows: Vec<Row>,
    loaded: bool,
    next: u64,
}

impl SettingsView {
    pub(super) fn load_formatters(&mut self, cx: &mut Context<Self>) {
        if !self.formatters.loaded {
            self.formatters.loaded = true;
            for f in prefs(cx).formatters {
                self.add_formatter(f, cx);
            }
        }
        // A program may have been installed since.
        let ids: Vec<u64> = self.formatters.rows.iter().map(|r| r.id).collect();
        for id in ids {
            self.check_formatter(id, cx);
        }
    }

    fn add_formatter(&mut self, f: Formatter, cx: &mut Context<Self>) {
        let id = self.formatters.next;
        self.formatters.next += 1;
        let mut field = |text: &str, hint: &'static str| {
            let e = cx.new(|cx| {
                let mut f = TextField::new(text, text.len()..text.len(), cx);
                f.set_hint(hint);
                f
            });
            let sub = cx.subscribe(&e, move |this, _, ev: &FieldEvent, cx| {
                if let FieldEvent::Changed(_) = ev {
                    this.keep_formatters(cx);
                    this.check_formatter(id, cx);
                }
            });
            (e, sub)
        };
        let (files, a) = field(&f.files, "ex, exs");
        let (command, b) = field(&f.command, "mix format -");
        self.formatters.rows.push(Row {
            id,
            files,
            command,
            wrong: None,
            checks: 0,
            _subs: [a, b],
        });
    }

    fn formatter(&self, id: u64, cx: &App) -> Option<Formatter> {
        let r = self.formatters.rows.iter().find(|r| r.id == id)?;
        Some(Formatter {
            files: r.files.read(cx).text().trim().into(),
            command: r.command.read(cx).text().trim().into(),
        })
    }

    fn keep_formatters(&mut self, cx: &mut Context<Self>) {
        let all: Vec<Formatter> = self
            .formatters
            .rows
            .iter()
            .filter_map(|r| self.formatter(r.id, cx))
            .filter(|f| *f != Formatter::default())
            .collect();
        if prefs_ref(cx).formatters != all {
            self.set(move |p| p.formatters = all, cx);
        }
    }

    /// Says what's wrong with a row, once looked for in the background: it reads the disk.
    fn check_formatter(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(f) = self.formatter(id, cx) else {
            return;
        };
        let Some(r) = self.formatters.rows.iter_mut().find(|r| r.id == id) else {
            return;
        };
        r.checks += 1;
        let check = r.checks;
        cx.spawn(async move |this, cx| {
            let wrong = cx
                .background_executor()
                .spawn(async move {
                    let blank = f == Formatter::default();
                    if blank { None } else { f.check().err() }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut rows = this.formatters.rows.iter_mut();
                if let Some(r) = rows.find(|r| r.id == id && r.checks == check) {
                    r.wrong = wrong;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn formatters_tab(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let fields = self.formatters.rows.iter();
        let fields = fields.flat_map(|r| [r.files.clone(), r.command.clone()]);
        let fields = fields.collect();
        // Set widths: in a column of unknown width a field's line comes out 0 wide.
        let (files_w, command_w) = (px(150.), px(520.));
        let list = div()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_color(t.muted).child(
                "Format runs your command for these files, before Ferry's own choice. The \
                 command gets the text on its standard input and prints it laid out.",
            ))
            .child(div().text_color(t.muted).child(
                "{file} is the file's path and {folder} its folder, for a formatter that looks \
                 for its settings there. Only use them with folders you trust: some settings \
                 run code.",
            ))
            .when(!self.formatters.rows.is_empty(), |d| {
                d.child(
                    div()
                        .pt_2()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .text_xs()
                        .text_color(t.muted)
                        .child(div().w(files_w).child("Extensions or file names"))
                        .child("Command"),
                )
            })
            .children(self.formatters.rows.iter().map(|r| {
                let id = r.id;
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(div().w(files_w).flex().child(r.files.clone()))
                            .child(div().w(command_w).flex().child(r.command.clone()))
                            .child(icon_button(
                                ("formatter-remove", id as usize),
                                Icon::Close,
                                "Remove this formatter",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| {
                                    this.formatters.rows.retain(|r| r.id != id);
                                    this.keep_formatters(cx);
                                    cx.notify();
                                }),
                            )),
                    )
                    .children(
                        r.wrong
                            .clone()
                            .map(|w| div().text_xs().text_color(t.danger).child(w)),
                    )
            }))
            .child(div().flex().child(word_button(
                "formatter-add",
                Some(Icon::Plus),
                "Add a formatter",
                false,
                t,
                cx.listener(|this, _, window, cx| {
                    this.add_formatter(Formatter::default(), cx);
                    if let Some(r) = this.formatters.rows.last() {
                        window.focus(&gpui::Focusable::focus_handle(r.files.read(cx), cx), cx);
                    }
                    cx.notify();
                }),
            )));
        crate::text_field::tab_between(list, fields).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn what_is_typed_is_kept_and_checked(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let look = gpui::WindowAppearance::Light;
            cx.set_global(crate::theme::Theme::new(look, Default::default()));
            cx.set_global(Prefs::default());
        });
        let (view, cx) = cx.add_window_view(|_, cx| SettingsView::new(cx));
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.go_to(Tab::Formatters, window, cx);
                v.add_formatter(Formatter::default(), cx);
                v.add_formatter(Formatter::default(), cx);
                let r = &v.formatters.rows[1];
                let (files, command) = (r.files.clone(), r.command.clone());
                files.update(cx, |f, cx| {
                    f.set_text("ex", cx);
                    cx.emit(FieldEvent::Changed("ex".into()));
                });
                command.update(cx, |f, cx| {
                    f.set_text("no-such-formatter -", cx);
                    cx.emit(FieldEvent::Changed("no-such-formatter -".into()));
                });
            })
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            // The row left blank isn't kept, and isn't an error.
            let kept = Formatter {
                files: "ex".into(),
                command: "no-such-formatter -".into(),
            };
            assert_eq!(prefs(cx).formatters, [kept]);
            assert_eq!(v.formatters.rows[0].wrong, None);
            let wrong = v.formatters.rows[1].wrong.clone().unwrap();
            assert!(wrong.contains("isn't installed"), "{wrong}");
            v.formatters.rows.pop();
            v.keep_formatters(cx);
            assert!(prefs(cx).formatters.is_empty());
        });
    }
}
