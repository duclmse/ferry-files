//! Format and Minify: the selection, else all of the text, laid out or made small by ferry-core's
//! `code` in the background, and put back as one undo step.

use super::*;
use ferry_core::code::{self, Code};

impl Editor {
    pub fn format(&mut self, cx: &mut Context<Self>) {
        self.lay_out("Formatting…", "It's laid out already.", code::format, cx);
    }

    pub fn minify(&mut self, cx: &mut Context<Self>) {
        self.lay_out("Minifying…", "It's as small as it gets.", code::minify, cx);
    }

    fn lay_out(
        &mut self,
        doing: &'static str,
        same: &'static str,
        f: fn(&Code) -> Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.laying_out {
            return;
        }
        let part = self.selection().map(|(a, b)| self.trimmed(a, b));
        let (text, start) = match part {
            Some((a, b)) => (self.between(a, b), a),
            None => (self.text(), (0, 0)),
        };
        if text.trim().is_empty() {
            self.tell("There's nothing here to lay out.", true, cx);
            return;
        }
        let line = &self.lines[start.0][..start.1];
        let code = Code {
            text,
            name: self.name.clone(),
            lang: self.lang,
            driver: self.driver.clone(),
            folder: self.folder.clone(),
            own: crate::settings::prefs_ref(cx).formatters.clone(),
            base: line[..line.len() - line.trim_start().len()].into(),
            above: start.0,
        };
        self.laying_out = true;
        self.tell(doing, false, cx);
        let edits = self.edits;
        cx.spawn(async move |this, cx| {
            let (old, new) = cx
                .background_executor()
                .spawn(async move {
                    let new = f(&code).map(|s| edits::lf(&s).into_owned());
                    (code.text, new)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.laying_out = false;
                match new {
                    _ if this.edits != edits => {
                        let words = "The text changed meanwhile, so it was left as it is.";
                        this.tell(words, true, cx);
                    }
                    Err(e) => this.tell(e, true, cx),
                    Ok(new) if new == old => this.tell(same, false, cx),
                    Ok(new) => {
                        // The work's note goes, if nothing else was said since.
                        if this.note.as_ref().is_some_and(|n| n.0 == doing) {
                            this.note = None;
                        }
                        this.put_laid_out(part, &new, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// `new` in place of `part`, then selected, or of all of the text, the cursor staying on its
    /// line as far as there is one.
    fn put_laid_out(&mut self, part: Option<(Pos, Pos)>, new: &str, cx: &mut Context<Self>) {
        let cursor = self.cursor;
        let (a, b) = part.unwrap_or_else(|| {
            let last = self.lines.len() - 1;
            ((0, 0), (last, self.lines[last].len()))
        });
        (self.anchor, self.cursor) = (Some(a), b);
        self.put(new, history::Kind::Other, cx);
        self.history.seal();
        if part.is_some() {
            self.anchor = Some(a);
        } else {
            self.anchor = None;
            self.cursor = text::clamp_pos(&self.lines, cursor);
        }
        // The lines are new: from the left edge again, the caret in view.
        self.hcol.set(0);
        self.reveal();
        cx.notify();
    }

    /// A selection without the white space at its ends, which stays as it is; what follows the
    /// start of its line's indent is then the line's text.
    fn trimmed(&self, (mut l0, mut b0): Pos, (mut l1, mut b1): Pos) -> (Pos, Pos) {
        while (l0, b0) < (l1, b1) {
            let end = if l0 == l1 { b1 } else { self.lines[l0].len() };
            let rest = &self.lines[l0][b0..end];
            b0 += rest.len() - rest.trim_start().len();
            if b0 < end || l0 == l1 {
                break;
            }
            (l0, b0) = (l0 + 1, 0);
        }
        while (l0, b0) < (l1, b1) {
            let from = if l0 == l1 { b0 } else { 0 };
            b1 = from + self.lines[l1][from..b1].trim_end().len();
            if b1 > from || l0 == l1 {
                break;
            }
            l1 -= 1;
            b1 = self.lines[l1].len();
        }
        ((l0, b0), (l1, b1))
    }

    /// The Format and Minify buttons, for a language they know.
    pub(super) fn layout_buttons(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let formats = code::formats(
            &self.name,
            self.lang,
            &crate::settings::prefs_ref(cx).formatters,
        );
        if self.read_only || !formats {
            return None;
        }
        let t = theme(cx);
        let button = |id,
                      icon,
                      what: &str,
                      key,
                      f: fn(&mut Self, &mut Context<Self>),
                      cx: &mut Context<Self>| {
            icon_button(
                id,
                icon,
                format!(
                    "{what} the selection, or all of the text{}",
                    keys_shown(key, cx)
                ),
                !self.laying_out,
                t,
                cx.listener(move |this, _, _, cx| f(this, cx)),
            )
            .into_any_element()
        };
        Some(
            div()
                .flex()
                .flex_row()
                .child(button(
                    "ed-format",
                    Icon::Format,
                    "Format",
                    "format",
                    Self::format,
                    cx,
                ))
                .when(code::minifies(&self.name, self.lang), |d| {
                    d.child(button(
                        "ed-minify",
                        Icon::Minify,
                        "Minify",
                        "minify",
                        Self::minify,
                        cx,
                    ))
                }),
        )
    }
}

/// " (⌥⌘L)": a command's keys, as Settings > Keyboard has them. Nothing when it has none.
fn keys_shown(id: &str, cx: &App) -> String {
    let keys = crate::keys::keys_of(crate::settings::prefs_ref(cx), id);
    let keys: Vec<String> = keys.iter().map(|k| crate::keys::shown(k)).collect();
    if keys.is_empty() {
        return String::new();
    }
    format!(" ({})", keys.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(name: &str, text: &str, cx: &mut gpui::TestAppContext) -> Entity<Editor> {
        let (name, text) = (name.to_string(), text.to_string());
        cx.update(|cx| cx.new(|cx| Editor::new(name, text, cx)))
    }

    #[gpui::test]
    fn all_of_the_text_is_one_undo_step(cx: &mut gpui::TestAppContext) {
        let ed = editor("a.json", "{\"a\":[],\"b\":{\"c\":1}}\n", cx);
        ed.update(cx, |e, cx| e.format(cx));
        cx.run_until_parked();
        ed.update(cx, |e, cx| {
            assert_eq!(
                e.text(),
                "{\n  \"a\": [],\n  \"b\": {\n    \"c\": 1\n  }\n}\n"
            );
            assert_eq!(
                (e.selection(), e.cursor, e.note.clone()),
                (None, (0, 0), None)
            );
            // Again: nothing to do, and no undo step.
            e.format(cx);
        });
        cx.run_until_parked();
        ed.update(cx, |e, cx| {
            assert_eq!(e.note.clone().unwrap().0, "It's laid out already.");
            assert!(e.is_dirty());
            e.minify(cx);
        });
        cx.run_until_parked();
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        cx.update(|window, cx| {
            ed.update(cx, |e, cx| {
                assert!(!e.text().trim_end().contains('\n'), "{}", e.text());
                e.undo(&Undo, window, cx);
                assert!(e.text().contains("  \"a\": []"));
                e.undo(&Undo, window, cx);
                assert!(!e.is_dirty());
            })
        });
    }

    #[gpui::test]
    fn a_selection_keeps_its_indent_and_the_rest(cx: &mut gpui::TestAppContext) {
        let ed = editor("a.http", "POST x\n\n  {\"a\":{\"b\":1}}  \n\nend", cx);
        ed.update(cx, |e, cx| {
            (e.anchor, e.cursor) = (Some((1, 0)), (4, 0));
            e.format(cx);
        });
        cx.run_until_parked();
        ed.update(cx, |e, cx| {
            assert_eq!(
                e.text(),
                "POST x\n\n  {\n    \"a\": {\n      \"b\": 1\n    }\n  }  \n\nend"
            );
            assert_eq!(e.selection(), Some(((2, 2), (6, 3))));
            // What's wrong is said with the file's own line, and nothing changes.
            (e.anchor, e.cursor) = (Some((3, 4)), (6, 3));
            e.minify(cx);
        });
        cx.run_until_parked();
        ed.read_with(cx, |e, _| {
            let (words, bad) = e.note.clone().unwrap();
            assert!(bad, "{words}");
            assert!(e.text().contains("      \"b\": 1"));
        });
    }

    #[gpui::test]
    fn text_typed_meanwhile_stays(cx: &mut gpui::TestAppContext) {
        let ed = editor("a.css", "a{b:c}", cx);
        ed.update(cx, |e, cx| {
            e.format(cx);
            e.type_text("x", cx);
        });
        cx.run_until_parked();
        ed.read_with(cx, |e, _| {
            assert_eq!(e.text(), "xa{b:c}");
            assert!(e.note.clone().unwrap().1 && !e.laying_out);
        });
    }

    /// Drawn with its buttons, and by its keys.
    #[gpui::test]
    fn the_keys_reach_it(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let look = gpui::WindowAppearance::Light;
            cx.set_global(crate::theme::Theme::new(look, Default::default()));
            cx.set_global(crate::settings::Prefs::default());
            bind_keys(cx);
        });
        let (ed, cx) =
            cx.add_window_view(|_, cx| Editor::new("a.json".into(), "[ {} ]".into(), cx));
        ed.update_in(cx, |e, window, cx| {
            assert!(e.layout_buttons(cx).is_some());
            e.focus(window, cx);
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "alt-cmd-l"
        } else {
            "ctrl-alt-l"
        });
        cx.run_until_parked();
        assert_eq!(ed.read_with(cx, |e, _| e.text()), "[\n  {}\n]");
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "alt-cmd-m"
        } else {
            "ctrl-alt-m"
        });
        cx.run_until_parked();
        assert_eq!(ed.read_with(cx, |e, _| e.text()), "[{}]");
    }

    #[cfg(unix)]
    #[gpui::test]
    fn the_users_own_formatter_is_used(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let look = gpui::WindowAppearance::Light;
            cx.set_global(crate::theme::Theme::new(look, Default::default()));
            cx.set_global(crate::settings::Prefs {
                formatters: vec![code::Formatter {
                    files: "zzz".into(),
                    command: "/usr/bin/sort -r".into(),
                }],
                ..Default::default()
            });
        });
        let ed = editor("a.zzz", "a\nb\n", cx);
        ed.update(cx, |e, cx| {
            assert!(e.layout_buttons(cx).is_some());
            e.format(cx);
        });
        cx.run_until_parked();
        ed.read_with(cx, |e, _| assert_eq!(e.text(), "b\na\n"));
    }

    #[gpui::test]
    fn sql_goes_by_its_database(cx: &mut gpui::TestAppContext) {
        let ed = editor("a.sql", "select  1 -- one\n", cx);
        ed.update(cx, |e, cx| {
            e.driver = Some("sqlite".into());
            e.minify(cx);
        });
        cx.run_until_parked();
        ed.read_with(cx, |e, _| assert_eq!(e.text().trim_end(), "select 1"));
    }
}
