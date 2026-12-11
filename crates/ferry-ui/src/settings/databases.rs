//! Settings > Databases: the extension drivers in the app's drivers folder (ferry-core's
//! `db::ext`), each turned on or off. The Databases view's connection form turns them on and off
//! too.

use super::*;
use crate::widgets::check_box;
use ferry_core::db::ext::{self, DbExt};

#[derive(Default)]
pub(super) struct Drivers {
    list: Option<Vec<DbExt>>,
    folder: String,
}

impl SettingsView {
    /// Looks for the drivers, in the background.
    pub(super) fn load_drivers(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (list, folder) = cx
                .background_executor()
                .spawn(async {
                    let folder = settings::app_folder("db-drivers")
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    (ext::list(), folder)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.drivers = Drivers {
                    list: Some(list),
                    folder,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Turns driver `name` on (after ferry-core checks it can be trusted and answers) or off.
    fn turn_driver(&mut self, name: String, on: bool, cx: &mut Context<Self>) {
        self.note = None;
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { ext::turn(name, on) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(list) => this.drivers.list = Some(list),
                    Err(e) => {
                        this.note = Some((e, true));
                        this.load_drivers(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn drivers_tab(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let row = || {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(t.line)
        };
        let folder = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child("The drivers folder")
                    .child(
                        path_link(
                            "drivers-folder",
                            self.drivers.folder.clone(),
                            &ferry_core::platform::app_path(std::path::Path::new(
                                &self.drivers.folder,
                            )),
                            false,
                            cx,
                        )
                        .text_xs()
                        .text_color(t.muted),
                    ),
            )
            .child(icon_button(
                "drivers-open",
                Icon::Folder,
                "Show in Ferry",
                true,
                t,
                cx.listener(|this, _, _, cx| this.show_folder("db-drivers", cx)),
            ))
            .child(icon_button(
                "drivers-again",
                Icon::Refresh,
                "Look for drivers again",
                true,
                t,
                cx.listener(|this, _, _, cx| this.load_drivers(cx)),
            ));
        let rows = match &self.drivers.list {
            None => div().py_2().text_color(t.muted).child("Looking…"),
            Some(l) if l.is_empty() => div().py_2().text_color(t.muted).child(
                "No drivers yet. Put a driver (a program named ferry-db-…) in the folder above.",
            ),
            Some(l) => div()
                .flex()
                .flex_col()
                .children(l.iter().enumerate().map(|(i, d)| {
                    let (name, on) = (d.name.clone(), d.on);
                    row()
                        .id(("driver", i))
                        .cursor_pointer()
                        .child(check_box(d.on, t))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(d.title.clone().unwrap_or_else(|| d.name.clone()))
                                .child(
                                    path_link(
                                        ("driver-path", i),
                                        ferry_core::platform::native(&d.path).display().to_string(),
                                        &d.path,
                                        true,
                                        cx,
                                    )
                                    .text_xs()
                                    .text_color(t.muted),
                                )
                                .children(
                                    d.problem
                                        .clone()
                                        .map(|p| div().text_xs().text_color(t.danger).child(p)),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.turn_driver(name.clone(), !on, cx)
                        }))
                })),
        };
        div()
            .p_4()
            .flex()
            .flex_col()
            // The same choice as on Connections: it holds for databases' passwords too.
            .child(self.secrets_choice(cx))
            .child(div().pb_2().text_color(t.muted).child(
                "A driver lets the Databases view open another kind of database. It runs as a \
                 program with your rights, so turn on only drivers you trust. One whose file \
                 changes is turned off until you turn it on again.",
            ))
            .child(folder)
            .child(rows)
            .into_any_element()
    }
}
