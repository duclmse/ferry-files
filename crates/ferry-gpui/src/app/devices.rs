//! Phones and disks: looking for them, connecting, Wi-Fi, ejecting, and following fsd.

use super::*;

impl Ferry {
    /// While the app runs: the computer's folders fsd sees change are listed again in the panes
    /// showing them (all the computer's, when fsd may have left some out).
    #[cfg(feature = "fsd")]
    pub(super) fn follow_fsd(&mut self, cx: &mut Context<Self>) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
        ferry_core::fsd::follow(move |dirs| {
            let _ = tx.unbounded_send(dirs);
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(dirs) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    for p in this.every() {
                        p.update(cx, |p, cx| {
                            if p.src == "mac" && (dirs.is_empty() || dirs.contains(&p.path)) {
                                p.load(cx);
                            }
                        });
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Looks for devices now and every few seconds while the window is open.
    pub(super) fn keep_looking(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            let Ok(st) = this.update(cx, |this, _| this.st.clone()) else {
                break;
            };
            let found = cx
                .background_executor()
                .spawn(async move {
                    let d = connect::look(&st);
                    (d, connect::connections(&st))
                })
                .await;
            let Ok(shares) = this.update(cx, |this, _| this.share_addrs()) else {
                break;
            };
            let mounts = cx
                .background_executor()
                .spawn(async move { smb::mounts(&shares) })
                .await;
            if this
                .update(cx, |this, cx| {
                    this.mounts = mounts;
                    this.found(found.0, found.1, cx)
                })
                .is_err()
            {
                break;
            }
            cx.background_executor().timer(LOOK_EVERY).await;
        })
        .detach();
    }

    pub(super) fn found(&mut self, devices: Devices, conns: Vec<Info>, cx: &mut Context<Self>) {
        for (id, name) in &devices.gone {
            self.note = Some((
                format!("{name} was disconnected: it's no longer on USB."),
                true,
            ));
            let home = places::home();
            for p in &self.every() {
                let (id, home) = (id.clone(), home.clone());
                p.update(cx, |p, cx| p.device_gone(&id, home, cx));
            }
        }
        // Plugged in: connected at once when Settings says so, each tried once.
        if prefs(cx).auto_connect {
            for f in devices.found.clone() {
                if self.tried.insert(f.usb.clone()) {
                    self.connect(
                        f.transport.to_string(),
                        f.which.clone(),
                        f.serial.clone(),
                        cx,
                    );
                }
            }
        }
        self.devices = devices;
        self.conns = conns;
        cx.notify();
    }

    pub(super) fn connect(
        &mut self,
        transport: String,
        which: String,
        serial: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let usb = format!("{transport}:{which}");
        if !self.connecting.insert(usb.clone()) {
            return;
        }
        self.note = None;
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            let got = cx
                .background_executor()
                .spawn(async move { connect::connect(&st2, &transport, Some(which), serial) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.connecting.remove(&usb);
                match got {
                    Ok(info) => {
                        this.conns = connect::connections(&st);
                        this.devices.found.retain(|f| f.usb != usb);
                        // Over Wi-Fi (adb's serial is the address): remembered, to connect again.
                        if let Some(a) = usb.strip_prefix("adb:").filter(|a| a.contains(':')) {
                            this.wifi.retain(|(_, x)| x != a);
                            this.wifi.insert(0, (info.label.clone(), a.to_string()));
                            this.wifi.truncate(8);
                            this.remember(cx);
                            if this.wifi_view.take().is_some() {
                                this.panel = None;
                            }
                        }
                        let pane = this.active_pane();
                        pane.update(cx, |p, cx| p.go(&info.id, info.default_dir.clone(), cx));
                    }
                    Err(e) => {
                        if let Some(v) = this.wifi_view.as_ref().and_then(|v| v.upgrade()) {
                            let e = e.clone();
                            v.update(cx, |v, cx| v.failed(e, cx));
                        }
                        this.note = Some((e, true))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The Connect over Wi-Fi panel.
    pub(super) fn open_wifi(&mut self, cx: &mut Context<Self>) {
        let saved = self.wifi.clone();
        let v = cx.new(|cx| WifiView::new(saved, cx));
        let sub = cx.subscribe(&v, |this, v, ev: &WifiEvent, cx| match ev {
            WifiEvent::Close => {
                this.panel = None;
                this.wifi_view = None;
                cx.notify();
            }
            WifiEvent::Connected(serial) => {
                // Not again by the automatic connect, which would find it on its next look.
                this.tried.insert(format!("adb:{serial}"));
                this.connect("adb".into(), serial.clone(), Some(serial.clone()), cx);
            }
            WifiEvent::Forget(a) => {
                this.wifi.retain(|(_, x)| x != a);
                this.remember(cx);
                let saved = this.wifi.clone();
                v.update(cx, |v, cx| v.set_saved(saved, cx));
            }
        });
        self.wifi_view = Some(v.downgrade());
        self.show_panel(v.into(), sub, cx);
    }

    /// At launch, with automatic connecting on: tries each address connected over Wi-Fi before
    /// once, quietly. (Android gives Wireless debugging a new port each time it's turned on, so
    /// an old address often won't answer; the Wi-Fi panel finds the new one.)
    pub(super) fn reconnect_wifi(&mut self, cx: &mut Context<Self>) {
        if !prefs(cx).auto_connect || self.wifi.is_empty() {
            return;
        }
        let list: Vec<String> = self.wifi.iter().map(|w| w.1.clone()).collect();
        cx.spawn(async move |this, cx| {
            for a in list {
                let got = cx
                    .background_executor()
                    .spawn(async move { ferry_core::devices::wifi::connect(&a) })
                    .await;
                if let Ok(serial) = got {
                    let _ = this.update(cx, |this, cx| {
                        this.tried.insert(format!("adb:{serial}"));
                        this.connect("adb".into(), serial.clone(), Some(serial), cx);
                    });
                }
            }
        })
        .detach();
    }

    pub(super) fn disconnect(&mut self, id: String, cx: &mut Context<Self>) {
        let st = self.st.clone();
        let home = places::home();
        for p in &self.every() {
            let (id, home) = (id.clone(), home.clone());
            p.update(cx, |p, cx| p.device_gone(&id, home, cx));
        }
        self.conns.retain(|c| c.id != id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            cx.background_executor()
                .spawn(async move { st2.close(&[id]) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.conns = connect::connections(&st);
                cx.notify();
            });
        })
        .detach();
    }

    /// Ejects the disk at `path`, once no copy is running; panes on it go home first.
    pub(super) fn eject(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.jobs.is_empty() {
            self.note = Some(("Wait for the copy to finish before ejecting.".into(), true));
            cx.notify();
            return;
        }
        let home = places::home();
        for p in &self.every() {
            let (path, home) = (path.clone(), home.clone());
            p.update(cx, |p, cx| {
                if p.src == "mac" && (p.path == path || p.path.starts_with(&format!("{path}/"))) {
                    p.go("mac", home, cx);
                }
            });
        }
        cx.spawn(async move |this, cx| {
            let p2 = path.clone();
            let done = cx
                .background_executor()
                .spawn(async move { ferry_core::platform::eject(&p2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => {
                        this.devices.drives.retain(|(_, p)| *p != path);
                        this.note = Some(("Ejected: it can be unplugged now.".into(), false));
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Unmounts the share mounted at `path`; panes inside it go home first.
    pub(super) fn unmount(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.jobs.is_empty() {
            self.note = Some((
                "Wait for the copy to finish before disconnecting.".into(),
                true,
            ));
            cx.notify();
            return;
        }
        let home = places::home();
        for p in &self.every() {
            let (path, home) = (path.clone(), home.clone());
            p.update(cx, |p, cx| {
                if p.src == "mac" && (p.path == path || p.path.starts_with(&format!("{path}/"))) {
                    p.go("mac", home, cx);
                }
            });
        }
        cx.spawn(async move |this, cx| {
            let p2 = path.clone();
            let done = cx
                .background_executor()
                .spawn(async move { smb::unmount(&p2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => this.mounts.retain(|m| m.path != path),
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
