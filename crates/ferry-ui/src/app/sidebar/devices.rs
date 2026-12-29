//! The sidebar's devices: phones and cameras, and how they're connecting.

use super::tree::badged;
use super::*;

/// How a phone is connected, as its badge says it, and in full for the badge's tooltip.
fn connection(transport: &str) -> (&'static str, &'static str) {
    match transport {
        "adb" => ("ADB", "Connected with adb (USB debugging)"),
        "mtp" => ("MTP", "Connected with MTP (File transfer)"),
        _ => ("iPhone", "Connected as an iPhone or iPad"),
    }
}

/// A small badge after a phone's name: how it's connected. `tip` is its tooltip, for a row that
/// has none of its own.
fn badge(id: String, transport: &str, tip: bool, t: crate::theme::Theme) -> impl IntoElement {
    let (short, full) = connection(transport);
    div()
        .id(SharedString::from(id))
        .flex_none()
        .px_1()
        .rounded(crate::theme::size::r6())
        .border_1()
        .border_color(t.line)
        .text_xs()
        .text_color(t.subtle)
        .child(short)
        .when(tip, |d| {
            d.tooltip(move |_, cx| crate::widgets::Tip::view(full.into(), cx))
        })
}

impl Ferry {
    /// Devices: each phone, its folders, and the ones being connected.
    pub(in crate::app) fn devices_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let mut devs = div().flex().flex_col();
        let list = crate::app::SideList::Devices;
        let phones: Vec<&Info> = self.conns.iter().filter(|i| super::is_phone(i)).collect();
        let order = self.row_order(list, cx);
        let follow = prefs(cx).follow_folder;
        let (here_src, here_path) = {
            let p = self.active_pane().read(cx);
            (p.src.clone(), p.path.clone())
        };
        for (at, n) in order.iter().copied().enumerate() {
            let Some(c) = phones.get(n).copied() else {
                continue;
            };
            let id = c.id.clone();
            // Its folders fold away under its name, remembered for the device; showing the
            // current folder, they show while the active pane is in one of them.
            // Kept by name before it was by serial number: that counts until it's folded again.
            let named = format!("dev:{}:{}", c.transport, c.label);
            let fold = format!("dev:{}", self.place_key(&c.id));
            let in_one = here_src == c.id
                && c.quick_dirs
                    .iter()
                    .any(|(_, p)| *p == here_path || inside(p, &here_path));
            let folded = {
                let p = prefs(cx);
                p.side_folded.contains(&fold) || p.side_folded.contains(&named)
            } && !(follow && in_one);
            let fold_button = (!c.quick_dirs.is_empty()).then(|| {
                Self::places_twisty(
                    format!("fold-{}", c.id).into(),
                    fold,
                    Some(named),
                    folded,
                    t,
                    cx,
                )
                .into_any_element()
            });
            let row = self.side_item_with(
                format!("dev-{}", c.id).into(),
                Icon::Phone,
                c.label.clone(),
                c.id.clone(),
                c.default_dir.clone(),
                0,
                false,
                fold_button,
                Some(badge(format!("how-{}", c.id), c.transport, true, t).into_any_element()),
                &[],
                cx,
            );
            let row = super::row_buttons(
                row,
                format!("dev-row-{}", c.id),
                icon_button(
                    SharedString::from(format!("disconnect-{}", c.id)),
                    Icon::Unplug,
                    format!("Disconnect {}", c.label),
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| this.disconnect(id.clone(), cx)),
                ),
                t,
            );
            let open = !folded && !c.quick_dirs.is_empty();
            let row = self.reorderable(row, list, at, c.label.clone().into(), open, cx);
            let mut kids = vec![];
            for (j, (name, path)) in c.quick_dirs.iter().enumerate().filter(|_| !folded) {
                let id = format!("dev-{}-{j}", c.id);
                let item = self.side_item(
                    id.clone().into(),
                    Icon::Folder,
                    name.clone(),
                    c.id.clone(),
                    path.clone(),
                    1,
                    true,
                    cx,
                );
                kids.push((1, item));
                kids.extend(self.side_kids(&id, &c.id, path, 1, cx));
            }
            devs = devs.child(self.with_kids(row, kids, list, at, cx));
        }
        // Phones not connected stay under those connected, as they come.
        let mut devs = div()
            .flex()
            .flex_col()
            .child(self.drop_list(devs, list, order.len(), cx));
        for f in &self.devices.found {
            let busy = self.connecting.contains(&f.usb);
            let (transport, which, serial) =
                (f.transport.to_string(), f.which.clone(), f.serial.clone());
            let group = SharedString::from(format!("found-{}", f.usb));
            devs = devs.child(
                div()
                    .relative()
                    .group(group.clone())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .mx(px(SIDE_MX))
                    // Its icon under the section's name, as a connected phone's arrow is.
                    .pl(side_icon_pl(1))
                    .pr_2()
                    .h(px(30.))
                    .child(icon(Icon::Phone, t.line))
                    .child(badged(
                        div().text_color(t.muted).child(f.name.clone()),
                        badge(format!("how-{}", f.usb), f.transport, true, t),
                    ))
                    .child(if busy {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(t.subtle)
                            .child("Connecting…")
                            .into_any_element()
                    } else {
                        super::on_hover(
                            group.clone(),
                            icon_button(
                                SharedString::from(format!("connect-{}", f.usb)),
                                Icon::Plug,
                                "Connect",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| {
                                    this.connect(
                                        transport.clone(),
                                        which.clone(),
                                        serial.clone(),
                                        cx,
                                    )
                                }),
                            ),
                            t,
                        )
                        .into_any_element()
                    }),
            );
        }
        // Connected before and not plugged in now: in red, at the bottom.
        let away = self.away_devices();
        for k in &away {
            let key = k.key.clone();
            let group = SharedString::from(format!("away-{}", k.key));
            let tip = SharedString::from(format!("{} isn't plugged in.", k.name));
            devs = devs.child(
                div()
                    .id(SharedString::from(format!("away-row-{}", k.key)))
                    .role(gpui::Role::Group)
                    .aria_label(tip.clone())
                    .relative()
                    .group(group.clone())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .mx(px(SIDE_MX))
                    // Its icon under the section's name, as a connected phone's arrow is.
                    .pl(side_icon_pl(1))
                    .pr_2()
                    .h(px(30.))
                    .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                    .child(icon(Icon::Phone, t.danger))
                    .child(badged(
                        div().text_color(t.danger).child(k.name.clone()),
                        badge(format!("how-{}", k.key), &k.transport, false, t),
                    ))
                    .child(super::on_hover(
                        group,
                        icon_button(
                            SharedString::from(format!("forget-{}", k.key)),
                            Icon::Close,
                            format!("Forget {}", k.name),
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.forget_device(&key, cx)),
                        ),
                        t,
                    )),
            );
        }
        if phones.is_empty() && self.devices.found.is_empty() && away.is_empty() {
            devs = devs.child(
                div()
                    .pl(side_note_pl())
                    .pr_3()
                    .py_1()
                    .text_xs()
                    .text_color(t.subtle)
                    .child("Plug in a phone with a USB cable to see it here."),
            );
        }
        if self.devices.adb_waiting {
            devs = devs.child(
                div()
                    .pl(side_note_pl())
                    .pr_3()
                    .py_1()
                    .text_xs()
                    .text_color(t.text)
                    .child(
                        "A phone is asking whether to allow this computer: allow it on the phone.",
                    ),
            );
        }
        devs
    }
}
