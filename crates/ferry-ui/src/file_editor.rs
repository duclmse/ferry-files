//! A text file on any device, edited: the text editor (`editor.rs`) with what a file needs.
//! Save writes through `Device::write` with the version the file was opened at, so a file
//! changed meanwhile on the device isn't written over, and the old one is backed up; each save
//! is kept in the file's local history.

use crate::editor::{Editor, EditorEvent};
use crate::icons::Icon;
use crate::theme::theme;
use crate::widgets::{icon_button, word_button};
use ferry_core::device::{DevError, Device, basename};
use ferry_core::local_history;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Window, div,
    prelude::*,
};
use std::rc::Rc;
use std::sync::Arc;

pub mod requests;

/// Bigger files open in their own app instead.
pub const TEXT_MAX: u64 = 5 * 1024 * 1024;

pub enum FileEvent {
    /// Done with: the pane shows its folder again.
    Closed,
    /// Saved: the folder it's in changed.
    Saved,
}

pub struct FileEditor {
    /// The text, in an editor that knows nothing of the file.
    pub text: Entity<Editor>,
    dev: Arc<Device>,
    path: String,
    /// What the file was when opened (or last saved), so a change made elsewhere is noticed.
    version: String,
    /// Writing it, or reading it again.
    busy: bool,
    /// A request file's answers, under the text, once its requests were run.
    answers: Option<requests::Answers>,
    _sub: Subscription,
}

/// The folder a file is in on this computer's disk; None on another device or in an archive.
fn folder_of(dev: &Device, path: &str) -> Option<std::path::PathBuf> {
    let on_disk = dev.place() == "pc" && !ferry_core::inside::is_inside(path);
    let file = on_disk.then(|| ferry_core::platform::native(path))?;
    file.parent().map(|p| p.to_path_buf())
}

impl EventEmitter<FileEvent> for FileEditor {}

impl Focusable for FileEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.text.focus_handle(cx)
    }
}

impl FileEditor {
    /// Opens `path` on `dev` (slow: on a background thread): its text and version.
    pub fn read(dev: &Device, path: &str) -> Result<(String, String), String> {
        let st = dev
            .stat(path)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("No such file: {path}"))?;
        if st.dir {
            return Err(format!("{path} is a folder."));
        }
        if st.size > TEXT_MAX {
            return Err(format!(
                "{} is too big to edit here ({} MB).",
                st.name,
                st.size / 1024 / 1024
            ));
        }
        let (data, version) = dev.read(path).map_err(|e| e.to_string())?;
        let text = String::from_utf8(data)
            .map_err(|_| format!("{} isn't UTF-8 text, so it can't be edited here.", st.name))?;
        Ok((text, version))
    }

    /// The file at `path` on `dev`, with the text and version `read` gave.
    pub fn new(
        dev: Arc<Device>,
        path: String,
        text: String,
        version: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = basename(&path).to_string();
        let folder = folder_of(&dev, &path);
        let text = cx.new(|cx| {
            let mut e = Editor::new(name, text, cx);
            e.folder = folder;
            e
        });
        let sub = cx.subscribe(&text, |this, _, ev: &EditorEvent, cx| match ev {
            EditorEvent::Save => this.write(true, cx),
            EditorEvent::Closed => cx.emit(FileEvent::Closed),
        });
        FileEditor {
            text,
            dev,
            path,
            version,
            busy: false,
            answers: None,
            _sub: sub,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// The file was renamed or moved: it's at `path` now.
    pub fn set_path(&mut self, path: String, cx: &mut Context<Self>) {
        let name = basename(&path).to_string();
        self.path = path;
        let folder = folder_of(&self.dev, &self.path);
        self.text.update(cx, |e, cx| {
            e.folder = folder;
            e.rename(name, cx);
        });
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.text.update(cx, |x, cx| x.focus(window, cx));
    }

    /// Whether there are changes not saved.
    pub fn is_dirty(&self, cx: &App) -> bool {
        self.text.read(cx).is_dirty()
    }

    /// Closes it; with changes not saved, once asked.
    pub fn leave(&self, cx: &mut Context<Self>) {
        self.text.update(cx, |e, cx| e.leave(cx));
    }

    fn tell(&self, words: impl Into<String>, bad: bool, cx: &mut Context<Self>) {
        self.text.update(cx, |e, cx| e.tell(words, bad, cx));
    }

    /// Writes the text back through `Device::write`, which refuses when the file changed on the
    /// device since it was opened (or saved), and backs up what it replaces. Without `check`,
    /// over a file that changed (its old contents are backed up as on any save).
    fn write(&mut self, check: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        // Typing during the save is a step of its own, so the state saved is known.
        let (text, state) = self.text.update(cx, |e, cx| {
            e.actions = None;
            e.tell("Saving…", false, cx);
            (e.saved_text(), e.seal())
        });
        let (dev, path, version) = (self.dev.clone(), self.path.clone(), self.version.clone());
        // Kept in the file's local history too, once written.
        let history = crate::settings::prefs(cx)
            .local_history
            .then(|| self.history_of());
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let base = check.then_some(version.as_str());
                    let done = dev.write(&path, text.as_bytes(), base, false);
                    if let (Ok(_), Some(r)) = (&done, history) {
                        let limits = local_history::Limits::default();
                        if let Err(e) = local_history::record(&r, text.as_bytes(), "Saved", limits)
                        {
                            eprintln!("Couldn't keep {path} in the local history: {e}");
                        }
                    }
                    done
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(w) => {
                        this.version = w.version;
                        this.text.update(cx, |e, cx| e.mark_saved(state, cx));
                        let words = match w.backup {
                            Some(_) => format!(
                                "Saved. The old one is backed up on {}.",
                                ferry_core::platform::COMPUTER
                            ),
                            None => "Saved.".into(),
                        };
                        this.tell(words, false, cx);
                        cx.emit(FileEvent::Saved);
                    }
                    Err(DevError::Conflict(m)) => {
                        this.offer_choice(cx);
                        this.tell(
                            format!("{m} Overwrite it with this text, or reload to see theirs."),
                            true,
                            cx,
                        );
                    }
                    Err(e) => this.tell(e.to_string(), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Save was refused because the file changed on the device: Overwrite and Reload, in the
    /// status bar.
    fn offer_choice(&self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        self.text.update(cx, |e, _| {
            e.actions = Some(Rc::new(move |cx: &mut App| {
                let t = theme(cx);
                let (over, again) = (me.clone(), me.clone());
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(word_button(
                        "ed-overwrite",
                        None,
                        "Overwrite",
                        false,
                        t,
                        move |_, _, cx| {
                            let _ = over.update(cx, |this, cx| this.write(false, cx));
                        },
                    ))
                    .child(icon_button(
                        "ed-reload",
                        Icon::Refresh,
                        "Load it again as it is now (Undo brings your changes back)",
                        true,
                        t,
                        move |_, _, cx| {
                            let _ = again.update(cx, |this, cx| this.reload(cx));
                        },
                    ))
                    .into_any_element()
            }));
        });
    }

    /// After a conflict: reads the file again as it is on the device, leaving the changes made
    /// here (Undo brings them back).
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.tell("Reloading…", false, cx);
        let (dev, path) = (self.dev.clone(), self.path.clone());
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { Self::read(&dev, &path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match read {
                    Ok((text, version)) => {
                        this.version = version;
                        this.text.update(cx, |e, cx| {
                            e.actions = None;
                            e.load_text(text, cx);
                        });
                        this.tell(
                            "Reloaded. Undo brings back the changes made here.",
                            false,
                            cx,
                        );
                    }
                    Err(e) => this.tell(e, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Where the file's local history is kept.
    pub fn history_of(&self) -> local_history::Resource {
        local_history::Resource::new(&self.dev.place(), self.dev.ident(), &self.path)
    }

    /// Puts back `text`, a save from the local history (from `when`), as one change: Undo
    /// brings back what was here, and it's written only when saved.
    pub fn put_back(&mut self, text: String, when: &str, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.text.update(cx, |e, cx| e.put_text(text, cx));
        self.tell(
            format!(
                "Put back the save from {when}. Save to keep it; Undo brings back what was here."
            ),
            false,
            cx,
        );
    }
}

impl Render for FileEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.with_answers(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Save refuses over a file that changed or went on the device, and offers the choice;
    /// Overwrite writes it, and Reload takes the file's text, which Undo takes back.
    #[gpui::test]
    fn a_file_changed_elsewhere_is_not_written_over(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            // No history of the test's file is kept with the user's.
            cx.set_global(crate::settings::Prefs {
                local_history: false,
                ..Default::default()
            });
        });
        let file = std::env::temp_dir().join(format!("ferry-file-ed-{}.txt", std::process::id()));
        std::fs::write(&file, "a\r\nb").unwrap();
        let path = ferry_core::platform::app_path(&file);
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let (text, version) = FileEditor::read(&dev, &path).unwrap();
        let saves = Rc::new(Cell::new(0));
        let ed = cx.update(|cx| cx.new(|cx| FileEditor::new(dev, path, text, version, cx)));
        let n = saves.clone();
        cx.update(|cx| {
            cx.subscribe(&ed, move |_, ev: &FileEvent, _| {
                if let FileEvent::Saved = ev {
                    n.set(n.get() + 1)
                }
            })
            .detach()
        });
        let put = |s: &str, cx: &mut gpui::TestAppContext| {
            ed.update(cx, |e, cx| {
                e.text.update(cx, |t, cx| t.put_text(s.into(), cx))
            })
        };
        // (changes not saved, the choice is offered)
        let state = |cx: &mut gpui::TestAppContext| {
            ed.read_with(cx, |e, cx| {
                (e.is_dirty(cx), e.text.read(cx).actions.is_some())
            })
        };
        // Save as ⌘S asks for it, from the editor inside.
        let save = |cx: &mut gpui::TestAppContext| {
            ed.update(cx, |e, cx| {
                e.text.update(cx, |_, cx| cx.emit(EditorEvent::Save))
            });
            cx.run_until_parked();
        };

        // Gone from the device: refused, then written again by Overwrite, as its lines ended.
        put("mine\nb", cx);
        std::fs::remove_file(&file).unwrap();
        save(cx);
        assert!(!file.exists());
        assert_eq!((state(cx), saves.get()), ((true, true), 0));
        ed.update(cx, |e, cx| e.write(false, cx));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine\r\nb");
        assert_eq!((state(cx), saves.get()), ((false, false), 1));

        // Changed on the device: refused, and Reload takes its text.
        put("mine again", cx);
        std::fs::write(&file, "theirs, longer").unwrap();
        save(cx);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs, longer");
        assert_eq!((state(cx), saves.get()), ((true, true), 1));
        ed.update(cx, |e, cx| e.reload(cx));
        cx.run_until_parked();
        let _ = std::fs::remove_file(&file);
        assert_eq!(state(cx), (false, false));
        let text = ed.read_with(cx, |e, _| e.text.clone());
        assert_eq!(text.read_with(cx, |t, _| t.all_text()), "theirs, longer");
    }

    /// ⌘↵ in a `.http` file sends the request the cursor is in, its variable filled in, and
    /// shows the answer under the text.
    #[gpui::test]
    fn a_request_is_sent_from_the_editor(cx: &mut gpui::TestAppContext) {
        use std::io::{BufRead, BufReader, Write};
        cx.executor().allow_parking();
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs {
                local_history: false,
                ..Default::default()
            });
        });
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut first = String::new();
            BufReader::new(s.try_clone().unwrap())
                .read_line(&mut first)
                .unwrap();
            let body = first.trim().to_string();
            let mut s = s;
            write!(
                s,
                "HTTP/1.1 201 Created\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let text = format!(
            "@port = {port}\n\n### @name made\nPOST http://127.0.0.1:{{{{port}}}}/things\n"
        );
        let path = ferry_core::platform::app_path(&std::env::temp_dir().join("ferry-run.http"));
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let ed = cx.update(|cx| cx.new(|cx| FileEditor::new(dev, path, text, "v".into(), cx)));
        ed.update(cx, |e, cx| e.run_requests(cx));
        for _ in 0..200 {
            cx.run_until_parked();
            let done = ed.read_with(cx, |e, _| {
                e.answers
                    .as_ref()
                    .is_some_and(|a| a.list.iter().all(|a| a.got.is_some()))
            });
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        server.join().unwrap();
        ed.read_with(cx, |e, _| {
            let a = e.answers.as_ref().unwrap();
            assert_eq!(a.list.len(), 1);
            assert_eq!(a.list[0].name, "made");
            let r = a.list[0].got.as_ref().unwrap().as_ref().unwrap();
            assert_eq!(r.status, 201);
            assert_eq!(r.body, "POST /things HTTP/1.1");
        });
    }

    /// Of several requests, the one at the cursor is marked; the one chosen is sent alone, and
    /// all of them when asked.
    #[gpui::test]
    fn a_request_is_chosen_before_it_is_sent(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
            crate::editor::bind_keys(cx);
            requests::bind_keys(cx);
        });
        // A port nothing listens on: they fail at once.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let text = format!(
            "### @name one\nGET http://127.0.0.1:{port}/1\n\n### @name two\nGET http://127.0.0.1:{port}/2\n"
        );
        let path = ferry_core::platform::app_path(&std::env::temp_dir().join("ferry-choose.http"));
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let (ed, cx) = cx.add_window_view(|_, cx| FileEditor::new(dev, path, text, "v".into(), cx));
        cx.update(|window, cx| ed.read(cx).text.read(cx).focus_handle(cx).focus(window, cx));
        cx.run_until_parked();
        let sent = |cx: &mut gpui::VisualTestContext| -> Vec<String> {
            cx.run_until_parked();
            ed.update(cx, |e, _| e.answers.take())
                .map(|a| a.list.into_iter().map(|a| a.name).collect())
                .unwrap_or_default()
        };
        cx.simulate_keystrokes("ctrl-enter");
        assert_eq!(sent(cx), [""; 0]);
        assert!(cx.debug_bounds("ed-choosing").is_some());
        cx.simulate_keystrokes("enter");
        assert_eq!(sent(cx), ["one"]);
        cx.simulate_keystrokes("ctrl-enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("down ctrl-enter");
        assert_eq!(sent(cx), ["two"]);
        cx.simulate_keystrokes("ctrl-enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("secondary-a enter");
        assert_eq!(sent(cx), ["one", "two"]);
        // Typing gives the choice up, and is typed.
        cx.simulate_keystrokes("ctrl-enter");
        cx.run_until_parked();
        cx.simulate_input("x");
        assert!(cx.debug_bounds("ed-choosing").is_none());
        assert!(ed.read_with(cx, |e, cx| e.text.read(cx).all_text().starts_with("x###")));
        assert_eq!(sent(cx), [""; 0]);
    }
}
