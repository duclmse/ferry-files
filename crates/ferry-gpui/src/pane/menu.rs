//! The context menu.

use super::*;

impl Pane {
    pub(super) fn with_player(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut crate::player::PlayerView, &mut Context<crate::player::PlayerView>),
    ) {
        if let Some((p, _)) = &self.player {
            p.update(cx, f);
        }
    }

    /// Upload: files picked on the computer are copied into this folder on the device.
    pub(super) fn upload(&mut self, _: &Upload, _: &mut Window, cx: &mut Context<Self>) {
        if self.src == "mac" {
            return;
        }
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Upload".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(files))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let (dev, dir) = (this.dev.clone(), this.path.clone());
                let n = files.len();
                this.work(
                    format!("Uploading {n} {}", if n == 1 { "file" } else { "files" }),
                    move || {
                        Ok(Some(
                            ferry_core::files::upload(&dev, &dir, &files).join("\n"),
                        ))
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// Download: the file picked is copied to where it's saved on the computer.
    pub(super) fn download(&mut self, _: &Download, _: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.chosen().into_iter().next().filter(|e| !e.dir) else {
            return;
        };
        if self.src == "mac" || self.selected.len() != 1 {
            return;
        }
        let home = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let to = cx.prompt_for_new_path(&home, Some(&e.name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = to.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let dev = this.dev.clone();
                this.work(
                    format!("Downloading {}", e.name),
                    move || {
                        ferry_core::files::download(&dev, &e.path, &dest)?;
                        Ok(Some(format!("Saved to {}", dest.display())))
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    pub(super) fn right_click(
        &mut self,
        i: Option<usize>,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        cx.emit(PaneEvent::Activated);
        if let Some(i) = i {
            if !self.selected.contains(&i) {
                self.selected = BTreeSet::from([i]);
                self.cursor = Some(i);
                self.show_preview(cx);
            }
        } else {
            self.selected.clear();
            self.show_preview(cx);
        }
        self.menu = Some((ev.position, i.is_some()));
        cx.notify();
    }

    pub(super) fn context_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, on_item) = self.menu?;
        let t = theme(cx);
        let one = self.selected.len() == 1;
        let one_file = one && self.chosen().first().is_some_and(|e| !e.dir);
        let mac = cfg!(target_os = "macos");
        let item = |id: &'static str,
                    i: Icon,
                    label: &'static str,
                    keys: &'static str,
                    enabled: bool,
                    act: Box<dyn gpui::Action>,
                    cx: &mut Context<Self>|
         -> gpui::AnyElement {
            menu_item(
                id,
                i,
                label,
                keys,
                enabled,
                t,
                cx.listener(move |this, _, window, cx| {
                    this.menu = None;
                    this.focus(window);
                    window.dispatch_action(act.boxed_clone(), cx);
                    cx.notify();
                }),
            )
            .into_any_element()
        };
        let mut m = menu_box(t);
        if on_item {
            m = m
                .child(item(
                    "m-open",
                    Icon::File,
                    "Open",
                    keys("↩", "Enter"),
                    one,
                    Box::new(Open),
                    cx,
                ))
                .child(item(
                    "m-rename",
                    Icon::Rename,
                    "Rename…",
                    "F2",
                    one,
                    Box::new(Rename),
                    cx,
                ))
                .when(self.src != "mac", |m| {
                    m.child(item(
                        "m-download",
                        Icon::Save,
                        DOWNLOAD,
                        "",
                        one_file,
                        Box::new(Download),
                        cx,
                    ))
                })
                .child(separator(t))
                .child(item(
                    "m-copy",
                    Icon::Copy,
                    "Copy",
                    keys("⌘C", "Ctrl+C"),
                    true,
                    Box::new(Copy),
                    cx,
                ))
                .child(item(
                    "m-cut",
                    Icon::Move,
                    "Cut",
                    keys("⌘X", "Ctrl+X"),
                    true,
                    Box::new(Cut),
                    cx,
                ))
                .child(item(
                    "m-to-other",
                    Icon::Copy,
                    "Copy to the other pane",
                    "F5",
                    true,
                    Box::new(CopyToOther),
                    cx,
                ))
                .child(item(
                    "m-move-other",
                    Icon::Move,
                    "Move to the other pane",
                    "F6",
                    true,
                    Box::new(MoveToOther),
                    cx,
                ))
                .child(item(
                    "m-edit",
                    Icon::Edit,
                    "Edit as text",
                    "",
                    one && self.chosen().first().is_some_and(|e| !e.dir),
                    Box::new(EditText),
                    cx,
                ))
                .child(item(
                    "m-look",
                    Icon::Eye,
                    QUICK_LOOK,
                    "",
                    one_file,
                    Box::new(QuickLook),
                    cx,
                ))
                // Elsewhere, Quick Look already opens the file in its default app.
                .when(mac, |m| {
                    m.child(item(
                        "m-in-app",
                        Icon::OpenOut,
                        "Open in default app",
                        "",
                        one_file,
                        Box::new(OpenInApp),
                        cx,
                    ))
                })
                .child(item(
                    "m-tab",
                    Icon::Plus,
                    "Open in a new tab",
                    "",
                    one && self.chosen().first().is_some_and(|e| e.dir),
                    Box::new(OpenInTab),
                    cx,
                ))
                .child(item(
                    "m-fav-item",
                    Icon::Star,
                    "Add to Favourites",
                    "",
                    self.src == "mac" && one && self.chosen().first().is_some_and(|e| e.dir),
                    Box::new(AddFav),
                    cx,
                ))
                .child(separator(t))
                .child(item(
                    "m-copy-name",
                    Icon::Copy,
                    "Copy name",
                    "",
                    true,
                    Box::new(CopyName),
                    cx,
                ))
                .child(item(
                    "m-copy-path",
                    Icon::Path,
                    "Copy path",
                    "",
                    true,
                    Box::new(CopyPath),
                    cx,
                ))
                .child(item(
                    "m-info",
                    Icon::Info,
                    PROPERTIES,
                    keys("⌘I", "Ctrl+I"),
                    self.src == "mac" && one,
                    Box::new(GetInfo),
                    cx,
                ))
                .child(separator(t))
                .child(item(
                    "m-delete",
                    Icon::Trash,
                    "Delete…",
                    keys("⌘⌫", "Delete"),
                    true,
                    Box::new(Delete),
                    cx,
                ))
                .child(item(
                    "m-script-item",
                    Icon::FileText,
                    "Run script…",
                    "",
                    true,
                    Box::new(crate::app::RunScript),
                    cx,
                ))
                .child(item(
                    "m-forever",
                    Icon::Trash,
                    "Delete permanently…",
                    keys("⇧⌫", "Shift+Delete"),
                    self.src == "mac",
                    Box::new(DeleteForever),
                    cx,
                ));
        } else {
            m = m
                .child(item(
                    "m-new",
                    Icon::FolderPlus,
                    "New folder…",
                    keys("⇧⌘N", "Ctrl+Shift+N"),
                    true,
                    Box::new(NewFolder),
                    cx,
                ))
                .child(item(
                    "m-new-file",
                    Icon::FileText,
                    "New text file…",
                    "",
                    true,
                    Box::new(NewTextFile),
                    cx,
                ))
                .when(self.src != "mac", |m| {
                    m.child(item(
                        "m-upload",
                        Icon::Upload,
                        "Upload files…",
                        "",
                        true,
                        Box::new(Upload),
                        cx,
                    ))
                })
                .child(item(
                    "m-paste",
                    Icon::Copy,
                    "Paste",
                    keys("⌘V", "Ctrl+V"),
                    true,
                    Box::new(Paste),
                    cx,
                ))
                .child(item(
                    "m-refresh",
                    Icon::Refresh,
                    "List again",
                    "",
                    true,
                    Box::new(Refresh),
                    cx,
                ))
                .child(item(
                    "m-replace",
                    Icon::Rename,
                    "Find and replace in names…",
                    keys("⌥⌘F", "Ctrl+Alt+F"),
                    !self.entries.is_empty() && self.found.is_none(),
                    Box::new(ReplaceNames),
                    cx,
                ))
                .child(item(
                    "m-copy-here",
                    Icon::Path,
                    "Copy path",
                    "",
                    true,
                    Box::new(CopyPath),
                    cx,
                ))
                .child(item(
                    "m-info-here",
                    Icon::Info,
                    PROPERTIES,
                    keys("⌘I", "Ctrl+I"),
                    self.src == "mac",
                    Box::new(GetInfo),
                    cx,
                ))
                .child(item(
                    "m-fav",
                    Icon::Star,
                    "Add this folder to Favourites",
                    "",
                    self.src == "mac",
                    Box::new(AddFav),
                    cx,
                ))
                .child(separator(t))
                .child(
                    div()
                        .px_2()
                        .pt_1()
                        .pb_0p5()
                        .child(panel_label("Sort by", t)),
                )
                .children(sort_items(self.sort, &item, cx))
                .child(
                    div()
                        .px_2()
                        .pt_1()
                        .pb_0p5()
                        .child(panel_label("Group by", t)),
                )
                .children(Group::ALL.map(|g| {
                    menu_item(
                        ("m-group", g as usize),
                        if g == self.group {
                            Icon::Check
                        } else {
                            Icon::Blank
                        },
                        g.label(),
                        "",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            this.set_group(g, cx)
                        }),
                    )
                    .into_any_element()
                }))
                .child(separator(t))
                .child(item(
                    "m-dupes",
                    Icon::Copy,
                    "Find duplicates…",
                    "",
                    true,
                    Box::new(crate::app::FindDupes),
                    cx,
                ))
                .child(item(
                    "m-compare",
                    Icon::Columns,
                    "Compare with the other pane",
                    "",
                    true,
                    Box::new(crate::app::CompareMarks),
                    cx,
                ))
                .child(item(
                    "m-sync",
                    Icon::Copy,
                    "Sync to the other pane…",
                    "",
                    true,
                    Box::new(crate::app::SyncOther),
                    cx,
                ))
                .child(item(
                    "m-library",
                    Icon::FileText,
                    "Books here (library)…",
                    "",
                    true,
                    Box::new(crate::app::OpenLibrary),
                    cx,
                ))
                .child(item(
                    "m-script",
                    Icon::FileText,
                    "Run script…",
                    "",
                    true,
                    Box::new(crate::app::RunScript),
                    cx,
                ))
                .child(item(
                    "m-import",
                    Icon::Down,
                    "Import photos from here…",
                    "",
                    true,
                    Box::new(crate::app::ImportPhotos),
                    cx,
                ));
        }
        Some(
            deferred(
                anchored().position(at).snap_to_window().child(
                    m.id("menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }
}
