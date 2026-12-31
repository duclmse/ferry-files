//! A text file on any device, edited: the text editor (`editor.rs`) with what a file needs.
//! Save writes through `Device::write` with the version the file was opened at, so a file
//! changed meanwhile on the device isn't written over, and the old one is backed up; each save
//! is kept in the file's local history.

use crate::editor::{Editor, EditorEvent};
use crate::icons::Icon;
use crate::theme::theme;
use crate::widgets::{icon_button, word_button};
use ferry_core::device::{DevError, Device, basename};
use ferry_core::encoding::Encoding;
use ferry_core::local_history;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Window, div,
    prelude::*,
};
use std::rc::Rc;
use std::sync::Arc;

mod changes;
pub mod requests;

/// Bigger files open in their own app instead.
pub const TEXT_MAX: u64 = 5 * 1024 * 1024;

pub enum FileEvent {
    /// Done with: the pane shows its folder again.
    Closed,
    /// Saved: the folder it's in changed.
    Saved,
}

/// A file's text, and the encoding it's saved back in.
pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
}

impl From<String> for Decoded {
    fn from(text: String) -> Self {
        Decoded {
            text,
            encoding: Encoding::Utf8,
        }
    }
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
    /// The encoding picked for it, kept when it's read again.
    read_as: Option<Encoding>,
    /// A request file's answers, under the text, once its requests were run.
    answers: Option<requests::Answers>,
    /// The git repository the file is in, as last looked.
    repo: Option<String>,
    /// Watches what its last commit has of the file (`changes.rs`).
    following: Option<gpui::Task<()>>,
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
    pub fn read(dev: &Device, path: &str) -> Result<(Decoded, String), String> {
        Self::read_as(dev, path, None)
    }

    /// `read`, in the encoding `picked` rather than the one its bytes say.
    fn read_as(
        dev: &Device,
        path: &str,
        picked: Option<Encoding>,
    ) -> Result<(Decoded, String), String> {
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
        let (text, encoding) = match picked {
            Some(e) => (e.decode_as(&data).map(|text| (text, e))).ok_or_else(|| {
                format!(
                    "{} can't be read as {}: some of its bytes aren't in it.",
                    st.name,
                    e.label()
                )
            })?,
            None => Encoding::decode(data)
                .ok_or_else(|| format!("{} isn't text, so it can't be edited here.", st.name))?,
        };
        Ok((Decoded { text, encoding }, version))
    }

    /// The file at `path` on `dev`, with the text and version `read` gave.
    pub fn new(
        dev: Arc<Device>,
        path: String,
        text: impl Into<Decoded>,
        version: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = basename(&path).to_string();
        let folder = folder_of(&dev, &path);
        let Decoded { text, encoding } = text.into();
        let text = cx.new(|cx| {
            let mut e = Editor::new(name, text, cx);
            e.folder = folder;
            e.encoding = encoding;
            e.encodings = true;
            e
        });
        let sub = cx.subscribe(&text, |this, _, ev: &EditorEvent, cx| match ev {
            EditorEvent::Save => this.write(true, cx),
            EditorEvent::ReadAs(e) => this.pick_encoding(*e, cx),
            EditorEvent::Closed => cx.emit(FileEvent::Closed),
            EditorEvent::WantBlame => this.read_blame(cx),
        });
        let mut this = FileEditor {
            text,
            dev,
            path,
            version,
            busy: false,
            read_as: None,
            answers: None,
            repo: None,
            following: None,
            _sub: sub,
        };
        this.follow(cx);
        this.offer_requests(cx);
        this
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
        self.follow(cx);
        self.offer_requests(cx);
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.text.update(cx, |x, cx| x.focus(window, cx));
    }

    /// Whether the file is on the computer's disk.
    pub fn on_computer(&self) -> bool {
        folder_of(&self.dev, &self.path).is_some()
    }

    /// Whether it's being saved or read again.
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Ferry changed the file on the disk: shows what it is now, unless there are changes here
    /// not saved, whose save will ask.
    pub fn changed_on_disk(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.is_dirty(cx) {
            return;
        }
        let (dev, path, picked) = (self.dev.clone(), self.path.clone(), self.read_as);
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { Self::read_as(&dev, &path, picked) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Typed in, or saved, while it was read.
                if this.busy || this.is_dirty(cx) {
                    return;
                }
                if let Ok((Decoded { text, encoding }, version)) = read
                    && version != this.version
                {
                    this.version = version;
                    this.text.update(cx, |e, cx| {
                        e.actions = None;
                        e.load_text(text, cx);
                        e.encoding = encoding;
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Its path and its text as it would be saved, when it has changes not saved and is on the
    /// computer's disk.
    pub fn unsaved(&self, cx: &App) -> Option<(String, ferry_core::find_in::Unsaved)> {
        let e = self.text.read(cx);
        (e.is_dirty() && self.on_computer()).then(|| {
            let unsaved = ferry_core::find_in::Unsaved {
                text: e.saved_text(),
                encoding: e.encoding,
            };
            (self.path.clone(), unsaved)
        })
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
        let me = cx.entity().downgrade();
        let places = [(self.dev.clone(), self.path.clone())];
        let go = move |cx: &mut gpui::App| {
            let _ = me.update(cx, |this, cx| this.write(check, cx));
        };
        if crate::ask::signed::first(&places, cx, go) {
            return;
        }
        let e = self.text.read(cx);
        let (encoding, text) = (e.encoding, e.saved_text());
        let data = match encoding.encode(&text) {
            Ok(data) => data,
            Err(at) => {
                let c = text[at..].chars().next().unwrap_or_default();
                // Whatever the file's line endings are, the editor's are `\n`.
                let all = e.all_text();
                let line = 1 + all[..all.find(c).unwrap_or(0)].matches('\n').count();
                self.offer_utf8(cx);
                self.tell(
                    format!(
                        "Not saved: {} has no “{c}” (line {line}). Take it out, or save the file as UTF-8.",
                        encoding.label()
                    ),
                    true,
                    cx,
                );
                return;
            }
        };
        self.busy = true;
        // Typing during the save is a step of its own, so the state saved is known.
        let state = self.text.update(cx, |e, cx| {
            e.actions = None;
            e.tell("Saving…", false, cx);
            e.seal()
        });
        let (dev, path, version) = (self.dev.clone(), self.path.clone(), self.version.clone());
        // Kept in the file's local history too, once written: as UTF-8, whatever the file is in.
        let history = crate::settings::prefs(cx)
            .local_history
            .then(|| self.history_of());
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let base = check.then_some(version.as_str());
                    let done = dev.write(&path, &data, base, false);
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

    /// Save was refused because the file's encoding lacks a character typed: Save as UTF-8, in
    /// the status bar.
    fn offer_utf8(&self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        self.text.update(cx, |e, _| {
            e.actions = Some(Rc::new(move |cx: &mut App| {
                let me = me.clone();
                word_button(
                    "ed-as-utf8",
                    None,
                    "Save as UTF-8",
                    false,
                    theme(cx),
                    move |_, _, cx| {
                        let _ = me.update(cx, |this, cx| this.write_as_utf8(cx));
                    },
                )
                .into_any_element()
            }));
        });
    }

    fn write_as_utf8(&mut self, cx: &mut Context<Self>) {
        self.text.update(cx, |e, _| e.encoding = Encoding::Utf8);
        self.read_as = None;
        self.write(true, cx);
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
        let (dev, path, picked) = (self.dev.clone(), self.path.clone(), self.read_as);
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { Self::read_as(&dev, &path, picked) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match read {
                    Ok((Decoded { text, encoding }, version)) => {
                        this.version = version;
                        this.text.update(cx, |e, cx| {
                            e.actions = None;
                            e.load_text(text, cx);
                            e.encoding = encoding;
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

    /// Reads the file again in the encoding picked in the status bar. Not with changes made here,
    /// which were typed into the text as it was read before.
    fn pick_encoding(&mut self, encoding: Encoding, cx: &mut Context<Self>) {
        if self.busy || encoding == self.text.read(cx).encoding {
            return;
        }
        if self.is_dirty(cx) {
            self.tell(
                "Save or undo your changes first, then pick the encoding.",
                true,
                cx,
            );
            return;
        }
        self.busy = true;
        let (dev, path) = (self.dev.clone(), self.path.clone());
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { Self::read_as(&dev, &path, Some(encoding)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match read {
                    // Typed while it was read: that text stays, in the encoding it's in.
                    Ok(_) if this.is_dirty(cx) => this.tell(
                        "Save or undo your changes first, then pick the encoding.",
                        true,
                        cx,
                    ),
                    Ok((Decoded { text, encoding }, version)) => {
                        this.version = version;
                        this.read_as = Some(encoding);
                        this.text.update(cx, |e, cx| {
                            e.actions = None;
                            e.load_as(text, encoding, cx);
                        });
                        this.tell(format!("Read as {}.", encoding.label()), false, cx);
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

    /// A file in another encoding than UTF-8 is saved in its own; one that lacks a character
    /// typed isn't saved until the file is made UTF-8.
    #[gpui::test]
    fn a_file_is_saved_in_its_encoding(cx: &mut gpui::TestAppContext) {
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
        let file = std::env::temp_dir().join(format!("ferry-encoded-{}.txt", std::process::id()));
        let path = ferry_core::platform::app_path(&file);
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let opened = |data: &[u8], cx: &mut gpui::TestAppContext| {
            std::fs::write(&file, data).unwrap();
            let (text, version) = FileEditor::read(&dev, &path).unwrap();
            let (dev, path) = (dev.clone(), path.clone());
            cx.update(|cx| cx.new(|cx| FileEditor::new(dev, path, text, version, cx)))
        };
        let save = |ed: &Entity<FileEditor>, text: &str, cx: &mut gpui::TestAppContext| {
            ed.update(cx, |e, cx| {
                e.text.update(cx, |t, cx| t.put_text(text.into(), cx));
                e.write(true, cx)
            });
            cx.run_until_parked();
        };

        let le = |s: &str| Encoding::Utf16Le.encode(s).unwrap();
        let ed = opened(&le("\u{feff}é\r\nb"), cx);
        save(&ed, "漢\nb", cx);
        assert_eq!(std::fs::read(&file).unwrap(), le("\u{feff}漢\r\nb"));

        let ed = opened(b"caf\xE9\nb", cx);
        save(&ed, "caf\u{e9} 5 €\nb", cx);
        assert_eq!(std::fs::read(&file).unwrap(), b"caf\xE9 5 \x80\nb");
        save(&ed, "café\n漢", cx);
        assert_eq!(std::fs::read(&file).unwrap(), b"caf\xE9 5 \x80\nb");
        ed.read_with(cx, |e, cx| {
            assert!(e.is_dirty(cx) && e.text.read(cx).actions.is_some())
        });
        ed.update(cx, |e, cx| e.write_as_utf8(cx));
        cx.run_until_parked();
        assert_eq!(std::fs::read(&file).unwrap(), "café\n漢".as_bytes());
        assert!(!ed.read_with(cx, |e, cx| e.is_dirty(cx)));

        // Guessed wrong, as so short a text can be: read again in the encoding picked, with
        // nothing to undo, and saved in it. Not with changes, nor in one it can't be in.
        let cyrillic = Encoding::all()
            .find(|e| e.label().contains("1251"))
            .unwrap();
        let ed = opened(b"\xE4\xE0\n", cx);
        let pick = |e: Encoding, cx: &mut gpui::TestAppContext| {
            ed.update(cx, |ed, cx| ed.pick_encoding(e, cx));
            cx.run_until_parked();
            ed.read_with(cx, |ed, cx| {
                let t = ed.text.read(cx);
                (t.encoding, t.all_text(), t.is_dirty())
            })
        };
        pick(Encoding::Latin1, cx);
        assert_eq!(
            pick(Encoding::Utf8, cx),
            (Encoding::Latin1, "äà\n".into(), false)
        );
        assert_eq!(pick(cyrillic, cx), (cyrillic, "да\n".into(), false));
        ed.update(cx, |ed, cx| {
            ed.text
                .update(cx, |t, cx| t.put_text("да, да\n".into(), cx))
        });
        assert_eq!(
            pick(Encoding::Latin1, cx),
            (cyrillic, "да, да\n".into(), true)
        );
        ed.update(cx, |ed, cx| ed.write(true, cx));
        cx.run_until_parked();
        assert_eq!(std::fs::read(&file).unwrap(), b"\xE4\xE0, \xE4\xE0\n");
        let _ = std::fs::remove_file(&file);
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

    /// A request's JavaScript runs from the editor, its logs and failed checks shown; where
    /// it can't run here, the request is sent all the same.
    #[cfg(feature = "bun")]
    #[gpui::test]
    fn a_requests_javascript_runs_from_the_editor(cx: &mut gpui::TestAppContext) {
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
            let (mut s, _) = l.accept().unwrap();
            let mut first = String::new();
            BufReader::new(s.try_clone().unwrap())
                .read_line(&mut first)
                .unwrap();
            write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
            )
            .unwrap();
            first
        });
        let text = format!(
            "@id = 1\n\n### @name js\n< {{% pm.collectionVariables.set('id', 2); %}}\n\
             GET http://127.0.0.1:{port}/{{{{id}}}}\n\n\
             > {{%\nconsole.log('got', pm.response.text());\n\
             test('status', () => pm.expect(pm.response.code).to.equal(201));\n%}}\n"
        );
        let path = ferry_core::platform::app_path(&std::env::temp_dir().join("ferry-js.http"));
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let ed = cx.update(|cx| cx.new(|cx| FileEditor::new(dev, path, text, "v".into(), cx)));
        ed.update(cx, |e, cx| e.run_requests(cx));
        for _ in 0..1000 {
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
        ed.read_with(cx, |e, _| {
            let a = &e.answers.as_ref().unwrap().list[0];
            assert!(matches!(a.got, Some(Ok(_))), "{:?}", a.script);
            let sent = server.join().unwrap();
            if let Some(why) = ferry_core::api::js_refusal() {
                eprintln!("sent without its scripts: {why}");
                assert!(sent.starts_with("GET /1 ") && a.script.is_none());
                return;
            }
            assert!(sent.starts_with("GET /2 "), "{sent}");
            let script = a.script.as_ref().unwrap();
            assert!(script.contains("got ok"), "{script}");
            assert!(script.contains("Expected 200 to equal 201"), "{script}");
            assert_eq!(a.failed, 1);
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
        // The answers show under the text, or beside it when asked, and either is dragged.
        cx.simulate_keystrokes("ctrl-enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let press = |cx: &mut gpui::VisualTestContext| {
            let at = cx.debug_bounds("api-answers-place").unwrap().center();
            cx.simulate_click(at, Default::default());
            cx.run_until_parked();
        };
        let (text, under) = (cx.debug_bounds("api-text"), cx.debug_bounds("api-answers"));
        let (text, under) = (text.unwrap(), under.unwrap());
        assert!(under.top() >= text.bottom() && under.size.width == text.size.width);
        press(cx);
        assert!(cx.debug_bounds("api-answers").is_none());
        let sides = |cx: &mut gpui::VisualTestContext| {
            let (l, r) = (
                cx.debug_bounds("api-text").unwrap(),
                cx.debug_bounds("api-answers-beside").unwrap(),
            );
            assert!(r.left() >= l.right() && r.size.height == l.size.height);
            assert_eq!(r.right(), text.right());
            r
        };
        let was = sides(cx);
        let from = gpui::point(was.left() + gpui::px(2.), was.center().y);
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        for by in [20., 60.] {
            let to = from + gpui::point(gpui::px(by), gpui::px(0.));
            cx.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
        }
        let to = from + gpui::point(gpui::px(60.), gpui::px(0.));
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        assert_eq!(sides(cx).size.width, was.size.width - gpui::px(62.));
        assert!(cx.update(|_, cx| crate::settings::prefs(cx).answers_beside));
        press(cx);
        assert_eq!(cx.debug_bounds("api-answers"), Some(under));
        assert_eq!(sent(cx), ["one"]);
        // Typing gives the choice up, and is typed.
        cx.simulate_keystrokes("ctrl-enter");
        cx.run_until_parked();
        cx.simulate_input("x");
        assert!(cx.debug_bounds("ed-choosing").is_none());
        assert!(ed.read_with(cx, |e, cx| e.text.read(cx).all_text().starts_with("x###")));
        assert_eq!(sent(cx), [""; 0]);
    }

    /// The gutter's button sends its request alone, wherever the cursor is; the buttons follow
    /// typing and the file's name.
    #[gpui::test]
    fn a_request_is_sent_from_the_gutter(cx: &mut gpui::TestAppContext) {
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
            "### @name one\nGET http://127.0.0.1:{port}/1\n\n### @name two\n# a note\nGET http://127.0.0.1:{port}/2\n"
        );
        let path = ferry_core::platform::app_path(&std::env::temp_dir().join("ferry-gutter.http"));
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let (ed, cx) = cx.add_window_view(|_, cx| FileEditor::new(dev, path, text, "v".into(), cx));
        cx.run_until_parked();
        let lines = |cx: &mut gpui::VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(200));
            cx.run_until_parked();
            ed.read_with(cx, |e, cx| e.text.read(cx).run_lines())
        };
        let press = |line: usize, cx: &mut gpui::VisualTestContext| -> Vec<String> {
            let at = match line {
                1 => cx.debug_bounds("ed-run-1"),
                5 => cx.debug_bounds("ed-run-5"),
                6 => cx.debug_bounds("ed-run-6"),
                _ => None,
            };
            cx.simulate_click(at.unwrap().center(), gpui::Modifiers::none());
            cx.run_until_parked();
            ed.update(cx, |e, _| e.answers.take())
                .map(|a| a.list.into_iter().map(|a| a.name).collect())
                .unwrap_or_default()
        };
        assert_eq!(lines(cx), [1, 5]);
        assert_eq!(press(5, cx), ["two"]);
        assert_eq!(press(1, cx), ["one"]);
        // The caret isn't moved by the click.
        let caret = ed.read_with(cx, |e, cx| e.text.read(cx).selected_range());
        assert_eq!(caret, 0..0);
        // A line put in above moves them at once, before they're found again.
        cx.simulate_keystrokes("enter");
        let now = ed.read_with(cx, |e, cx| e.text.read(cx).run_lines());
        assert_eq!(now, [2, 6]);
        assert_eq!(press(6, cx), ["two"]);
        assert_eq!(lines(cx), [2, 6]);
        // As a file of another kind it has none.
        ed.update(cx, |e, cx| e.set_path("/a.txt".into(), cx));
        assert_eq!(lines(cx), [0usize; 0]);
        assert!(cx.debug_bounds("ed-run-2").is_none());
    }
}
