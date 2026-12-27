//! Phones and disks: looking for them, connecting, Wi-Fi, ejecting, and following fsd.

use super::debounce::{Changed, Debounce};
use super::*;
use std::time::Instant;

impl Ferry {
    /// While the app runs: the computer's folders seen to change are listed again in the panes
    /// showing them, the first change at once. They're told by fsd (all the computer's, when it
    /// may have left some out), and for the folders shown by the system itself
    /// (`platform::follow_folders`), without fsd and on disks it doesn't follow.
    pub(super) fn follow_changes(&mut self, cx: &mut Context<Self>) {
        let (tx, rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
        let to = tx.clone();
        // What the system tells is passed to fsd, never what fsd tells: it would go round.
        #[cfg(feature = "fsd")]
        let checker = {
            let checker = ferry_core::fsd::Checker::start();
            self.checker = Some(checker.clone());
            checker
        };
        self.followed = ferry_core::platform::follow_folders(move |dirs| {
            #[cfg(feature = "fsd")]
            checker.check(dirs.clone());
            let _ = to.unbounded_send(dirs);
        });
        #[cfg(feature = "fsd")]
        {
            // The rules get fsd's alone, once they've settled: a file gone from one folder and
            // new in another is a move to them only when both are told together.
            let (rules, settled) = futures::channel::mpsc::unbounded::<Vec<String>>();
            ferry_core::fsd::follow_at_once(move |dirs| {
                let _ = rules.unbounded_send(dirs.clone());
                let _ = tx.unbounded_send(dirs);
            });
            cx.spawn(async move |this, cx| {
                gathered(settled, debounced(), cx, |changed, cx| {
                    this.update(cx, |_, cx| {
                        crate::rules::folders(
                            match changed {
                                Changed::All => None,
                                Changed::Some(dirs) => Some(dirs.into_iter().collect()),
                            },
                            cx,
                        );
                    })
                    .is_ok()
                })
                .await
            })
            .detach();
        }
        #[cfg(not(feature = "fsd"))]
        drop(tx);
        cx.spawn(async move |this, cx| {
            gathered(rx, debounced().at_once(), cx, |changed, cx| {
                this.update(cx, |this, cx| this.list_changed(&changed, cx))
                    .is_ok()
            })
            .await
        })
        .detach();
        // Its own redraws follow every change of tabs; the panes' are observed in `watch`.
        cx.observe_self(|this, cx| this.follow_shown(cx)).detach();
        self.follow_shown(cx);
    }

    fn list_changed(&mut self, changed: &Changed, cx: &mut Context<Self>) {
        for p in self.every() {
            let shown = self.panes.contains(&p);
            p.update(cx, |p, cx| {
                let hit = match changed {
                    Changed::All => p.src == "pc",
                    Changed::Some(dirs) => dirs.iter().any(|d| p.lists("pc", d)),
                };
                if hit {
                    p.reload(shown, cx);
                }
            });
        }
    }

    /// Has the system tell of changes in the folders the panes list now, the shown ones' first,
    /// and fsd check those just opened.
    pub(super) fn follow_shown(&mut self, cx: &gpui::App) {
        let mut now: Vec<String> = vec![];
        for p in self.panes.iter().chain(self.tabs.iter().flatten()) {
            for d in p.read(cx).on_computer() {
                if now.len() < FOLLOWED_MAX && !now.contains(d) {
                    now.push(d.clone());
                }
            }
        }
        if now == self.shown_dirs {
            return;
        }
        #[cfg(feature = "fsd")]
        if let Some(checker) = &self.checker {
            let opened = now.iter().filter(|d| !self.shown_dirs.contains(d));
            checker.check(opened.cloned().collect());
        }
        if let Some(followed) = &mut self.followed {
            followed.set(now.clone());
        }
        self.shown_dirs = now;
    }

    /// Looks for devices now, then again when something changes: a device plugged into USB or
    /// taken out (`usb::watch`), one adb sees come, go or allow this computer (`adb::watch`), a
    /// disk or share mounted (`platform::watch_mounts`). A look follows each change, once a burst
    /// of them is over, and another `FOLLOW_UP` later (a phone can take a moment to show as MTP,
    /// and one is gone only when missing at two looks). Only a USB change lists the USB devices
    /// again. The rest (an iPhone's name once it trusts this computer) is caught every
    /// `SAFETY_NET`. A watcher that stops is started again, up to `RESTARTS` times in all, with
    /// a look at once for what it may have missed; while USB, adb (when installed) or the mounts
    /// aren't followed, devices are looked for every few seconds instead, each look listing USB.
    pub(super) fn keep_looking(&mut self, cx: &mut Context<Self>) {
        use futures::{FutureExt, StreamExt};
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Heard>();
        let mut on = Watcher::ALL.map(|w| start(w, &tx));
        // Without adb there's nothing of it to follow; installed later, the looks find it.
        let adb_wanted = on[Watcher::Adb as usize];
        let mut restarts = 0u8;
        let mut last = String::new();
        // Looks left that list the USB devices, and that come `FOLLOW_UP` after the one before.
        let mut scans = 1u8;
        let mut follow_ups = 0u8;
        // Devices that came on USB since the last look: their serial numbers, and when.
        let mut plugged: Vec<(Option<String>, Instant)> = vec![];
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(st) = this.update(cx, |this, _| this.st.clone()) else {
                    break;
                };
                let followed = on[Watcher::Usb as usize]
                    && on[Watcher::Mounts as usize]
                    && (on[Watcher::Adb as usize] || !adb_wanted);
                let scan = scans > 0 || !followed;
                scans = scans.saturating_sub(1);
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        let d = if scan {
                            connect::look(&st)
                        } else {
                            connect::look_unplugged(&st)
                        };
                        (d, connect::connections(&st), crate::offline::disks())
                    })
                    .await;
                let (found, offline) = ((found.0, found.1), found.2);
                let Ok((shares, auto)) =
                    this.update(cx, |this, cx| (this.share_addrs(), prefs(cx).auto_connect))
                else {
                    break;
                };
                // The mount table is read only when there are shares to match it against.
                let mounts = if shares.is_empty() {
                    vec![]
                } else {
                    cx.background_executor()
                        .spawn(async move { smb::mounts(&shares) })
                        .await
                };
                // Nothing is drawn again when nothing changed (a disconnection is always acted on).
                // `found` reads the automatic connecting choice too: turning it on acts on what is listed.
                let now = format!("{:?}", (&found.0, &found.1, &mounts, auto, &offline));
                let changed = now != last || !found.0.gone.is_empty();
                last = now;
                let Ok(active) = this.update(cx, |this, cx| {
                    if changed {
                        this.mounts = mounts;
                        cx.set_global(crate::offline::Known(offline.clone()));
                        this.offline = offline;
                        this.found(found.0, found.1, cx);
                    }
                    this.plugged_in(std::mem::take(&mut plugged), cx);
                    this.window
                        .update(cx, |_, window, _| window.is_window_active())
                        .unwrap_or(true)
                }) else {
                    break;
                };
                let wait = if !followed {
                    look_every(active)
                } else if follow_ups > 0 {
                    follow_ups -= 1;
                    FOLLOW_UP
                } else {
                    SAFETY_NET
                };
                let wait = cx.background_executor().timer(wait);
                let mut heard = vec![];
                futures::select! {
                    ev = rx.next().fuse() => if let Some(ev) = ev {
                        heard.push(ev);
                        // A burst of changes (a phone switching modes) is looked at once it's over.
                        loop {
                            futures::select! {
                                more = rx.next().fuse() => match more {
                                    Some(ev) => heard.push(ev),
                                    None => break,
                                },
                                _ = cx.background_executor().timer(SETTLE).fuse() => break,
                            }
                        }
                    },
                    _ = wait.fuse() => {}
                }
                for ev in heard {
                    match ev {
                        Heard::Changed(w) => {
                            if w == Watcher::Usb {
                                scans = 2;
                            }
                            follow_ups = 1;
                        }
                        Heard::Plugged(serial, at) => plugged.push((serial, at)),
                        Heard::Stopped(w) if on[w as usize] => {
                            eprintln!("Stopped following {}.", w.what());
                            scans = scans.max(1);
                            on[w as usize] = restarts < RESTARTS && {
                                restarts += 1;
                                start(w, &tx)
                            };
                        }
                        Heard::Stopped(_) => {}
                    }
                }
            }
        })
        .detach();
    }

    pub(super) fn found(&mut self, mut devices: Devices, conns: Vec<Info>, cx: &mut Context<Self>) {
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
        // Known by its serial number, a phone is called as it was when connected, not by what USB or
        // libmtp calls its model.
        for f in &mut devices.found {
            let key = device_key(f.serial.as_deref(), Some(&f.usb));
            if let Some(k) = self.known.iter().find(|k| Some(&k.key) == key.as_ref()) {
                f.name = k.name.clone();
            }
        }
        // Unplugged: plugged in again, it's connected again, and tried again from the start.
        self.tried.retain(|u| {
            devices.found.iter().any(|f| f.usb == *u)
                || conns.iter().any(|c| c.usb.as_deref() == Some(u))
        });
        self.retries.retain(|k, _| {
            devices
                .found
                .iter()
                .any(|f| retry_key(f.transport, &f.which, f.serial.as_deref()) == *k)
        });
        self.devices = devices;
        // Devices connected since the last look start the rules for them.
        for c in conns.iter().filter(|c| c.id != "pc") {
            if !self.conns.iter().any(|o| o.id == c.id)
                && let Ok(dev) = self.st.source(Some(&c.id))
            {
                crate::rules::device(dev, c.default_dir.clone(), cx);
            }
        }
        self.conns = conns;
        self.auto_connect(cx);
        self.note_known(cx);
        cx.notify();
    }

    /// Devices that came on USB, as (serial number, when): each is connected as if plugged in for
    /// the first time, now and not after the wait it had, even if it was disconnected before.
    /// Taken out and put back quickly, a phone can be in the same place at every look, so this
    /// goes by USB's own news. One that came back as Ferry opened it or let go of it was reset by
    /// that, not plugged in: it keeps its wait, or stays disconnected.
    fn plugged_in(&mut self, came: Vec<(Option<String>, Instant)>, cx: &mut Context<Self>) {
        let mut again = false;
        for f in &self.devices.found {
            let id = phone_id(f.serial.as_deref(), &f.usb);
            let came = came.iter().any(|(serial, at)| {
                phone_id(serial.as_deref(), &f.usb) == id && !self.handled.at(&id, *at)
            });
            if came && !self.connecting.contains(&f.usb) {
                self.tried.remove(&f.usb);
                self.retries
                    .remove(&retry_key(f.transport, &f.which, f.serial.as_deref()));
                again = true;
            }
        }
        if again {
            self.auto_connect(cx);
            cx.notify();
        }
    }

    /// Plugged in: connected at once when Settings says so, one way per phone. One that doesn't
    /// connect (a phone not unlocked yet, an iPhone not trusting this computer) is tried again,
    /// each time after twice as long (`retry_after`), until it connects or is unplugged.
    pub(super) fn auto_connect(&mut self, cx: &mut Context<Self>) {
        if !prefs(cx).auto_connect {
            self.retries.clear();
            return;
        }
        let serials: Vec<Option<String>> = self.conns.iter().map(|c| c.serial.clone()).collect();
        let now = Instant::now();
        let picked: Vec<_> = connect::to_connect(&self.devices.found, &serials, &self.tried)
            .into_iter()
            .filter(|f| {
                self.retries
                    .get(&retry_key(f.transport, &f.which, f.serial.as_deref()))
                    .is_none_or(|r| r.at <= now)
            })
            .cloned()
            .collect();
        for f in picked {
            self.retries
                .entry(retry_key(f.transport, &f.which, f.serial.as_deref()))
                .or_insert(Retry {
                    failures: 0,
                    at: now,
                });
            self.connect(f.transport.to_string(), f.which, f.serial, cx);
        }
    }

    /// Imports the photos in phone `id`'s camera folders into Pictures, as Import photos would.
    fn import_on_connect(&mut self, id: String, label: String, cx: &mut Context<Self>) {
        let Ok(dev) = self.st.source(Some(&id)) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let dirs = cx
                .background_executor()
                .spawn(async move { ferry_core::import::camera_dirs(&dev) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let to = (
                    "pc".to_string(),
                    ferry_core::device::join(&crate::places::home(), "Pictures"),
                    this.st.pc.label(),
                );
                let saved = prefs(cx).import_pattern;
                let pattern = crate::import::PATTERNS
                    .iter()
                    .find(|p| p.0 == saved)
                    .map_or("y/m", |p| p.0);
                for d in dirs {
                    this.import(
                        (id.clone(), d, label.clone()),
                        to.clone(),
                        pattern,
                        false,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    /// Remembers the phones connected now, so they're listed once they're unplugged.
    pub(super) fn note_known(&mut self, cx: &mut Context<Self>) {
        let mut known = self.known.clone();
        for c in self.conns.iter().filter(|c| is_phone(c.transport)) {
            if let Some(key) = device_key(c.serial.as_deref(), c.usb.as_deref()) {
                known.retain(|k| k.key != key);
                known.insert(
                    0,
                    crate::store::KnownDevice {
                        key,
                        name: c.label.clone(),
                        transport: c.transport.to_string(),
                    },
                );
            }
        }
        known.truncate(KNOWN_MAX);
        // Saved only when that changed: the phones connected now are first already.
        if known != self.known {
            self.known = known;
            self.remember(cx);
        }
    }

    /// Forgets device `key`: it's no longer listed while unplugged.
    pub(super) fn forget_device(&mut self, key: &str, cx: &mut Context<Self>) {
        self.known.retain(|k| k.key != key);
        self.remember(cx);
        cx.notify();
    }

    /// The devices connected before that are neither connected nor plugged in now.
    pub(super) fn away_devices(&self) -> Vec<&crate::store::KnownDevice> {
        let here: Vec<String> = self
            .conns
            .iter()
            .filter_map(|c| device_key(c.serial.as_deref(), c.usb.as_deref()))
            .chain(
                self.devices
                    .found
                    .iter()
                    .filter_map(|f| device_key(f.serial.as_deref(), Some(&f.usb))),
            )
            .collect();
        self.known
            .iter()
            .filter(|k| !here.contains(&k.key))
            .collect()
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
        let retry = retry_key(&transport, &which, serial.as_deref());
        let phone = phone_id(serial.as_deref(), &usb);
        self.handled.start(&phone, Instant::now());
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            let got = cx
                .background_executor()
                .spawn(async move { connect::connect(&st2, &transport, Some(which), serial) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.connecting.remove(&usb);
                this.handled.end(&phone, Instant::now());
                match got {
                    Ok(info) => {
                        // Left alone from now on: disconnected, it stays so until unplugged.
                        this.retries.remove(&retry);
                        this.tried.insert(usb.clone());
                        this.conns = connect::connections(&st);
                        this.devices.found.retain(|f| f.usb != usb);
                        this.note_known(cx);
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
                        this.go_device(&info.id, info.default_dir.clone(), cx);
                        if prefs(cx).auto_import {
                            this.import_on_connect(info.id.clone(), info.label.clone(), cx);
                        }
                    }
                    Err(e) => {
                        if let Some(v) = this.wifi_view.as_ref().and_then(|v| v.upgrade()) {
                            let e = e.clone();
                            v.update(cx, |v, cx| v.failed(e, cx));
                        }
                        match this.retries.get_mut(&retry) {
                            // Connecting on its own: again later, while it's plugged in.
                            Some(r) => {
                                r.failures += 1;
                                let wait = retry_after(r.failures);
                                r.at = Instant::now() + wait;
                                let stop = if e.ends_with(['.', '!', '?']) {
                                    ""
                                } else {
                                    "."
                                };
                                this.note = Some((
                                    format!("{e}{stop} Trying again in {}.", wait_words(wait)),
                                    true,
                                ));
                                cx.spawn(async move |this, cx| {
                                    cx.background_executor().timer(wait).await;
                                    let _ = this.update(cx, |this, cx| {
                                        this.auto_connect(cx);
                                        cx.notify();
                                    });
                                })
                                .detach();
                            }
                            None => this.note = Some((e, true)),
                        }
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
        // Let go of, a phone may be reset, which isn't plugging it in again.
        let phone = self
            .conns
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| Some(phone_id(c.serial.as_deref(), c.usb.as_deref()?)));
        if let Some(phone) = &phone {
            self.handled.start(phone, Instant::now());
        }
        self.conns.retain(|c| c.id != id);
        self.web_forget(&id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            cx.background_executor()
                .spawn(async move { st2.close(&[id]) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(phone) = &phone {
                    this.handled.end(phone, Instant::now());
                }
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
                if p.src == "pc" && (p.path == path || p.path.starts_with(&format!("{path}/"))) {
                    p.open_place("pc", home, cx);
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
                if p.src == "pc" && (p.path == path || p.path.starts_with(&format!("{path}/"))) {
                    p.open_place("pc", home, cx);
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

/// What tells `keep_looking` that devices may have changed.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Watcher {
    Usb,
    Adb,
    Mounts,
}

impl Watcher {
    const ALL: [Watcher; 3] = [Watcher::Usb, Watcher::Adb, Watcher::Mounts];

    fn what(self) -> &'static str {
        match self {
            Watcher::Usb => "USB",
            Watcher::Adb => "adb's devices",
            Watcher::Mounts => "the mounted disks",
        }
    }
}

/// A device connecting on its own that hasn't yet: how often it failed, and when it's tried next.
#[derive(Clone, Copy, Debug)]
pub(super) struct Retry {
    failures: u32,
    at: Instant,
}

/// What a device's wait is kept by: its serial number, as a reset can give it another place on
/// USB, else that place.
fn retry_key(transport: &str, which: &str, serial: Option<&str>) -> String {
    let id = serial.filter(|s| !s.is_empty()).unwrap_or(which);
    format!("{transport}:{id}")
}

/// The same for a phone however it's connected: its serial number (an iPhone's UDID is that with
/// a dash), else its place on USB.
fn phone_id(serial: Option<&str>, usb: &str) -> String {
    match serial.filter(|s| !s.is_empty()) {
        Some(s) => s.replace('-', "").to_ascii_lowercase(),
        None => usb.to_string(),
    }
}

/// When each phone was last being opened or let go of, as (`phone_id`, start, end): libmtp can
/// reset it then, and USB says it came as if it had been plugged in.
#[derive(Default)]
pub(super) struct Handled(Vec<(String, Instant, Option<Instant>)>);

impl Handled {
    /// How long after the end USB may still tell of a reset.
    const LATE: Duration = Duration::from_secs(3);

    fn start(&mut self, phone: &str, now: Instant) {
        self.0.push((phone.to_string(), now, None));
        // Enough for news that waited for a look to be told from a plug.
        if self.0.len() > 32 {
            self.0.remove(0);
        }
    }

    fn end(&mut self, phone: &str, now: Instant) {
        for h in &mut self.0 {
            if h.0 == phone {
                h.2.get_or_insert(now);
            }
        }
    }

    /// Whether `phone` was being opened or let go of at `at`, or just had been.
    fn at(&self, phone: &str, at: Instant) -> bool {
        self.0.iter().any(|(p, start, end)| {
            p == phone && *start <= at && end.is_none_or(|end| at <= end + Self::LATE)
        })
    }
}

/// How long after its `failures`th failure a device is tried again: 2 s, then twice as long each
/// time, up to 2 minutes, so a phone left plugged in and locked isn't asked all the time.
fn retry_after(failures: u32) -> Duration {
    const FIRST: Duration = Duration::from_secs(2);
    const MOST: Duration = Duration::from_secs(120);
    FIRST
        .checked_mul(1u32 << failures.saturating_sub(1).min(16))
        .map_or(MOST, |d| d.min(MOST))
}

/// "5 seconds", "2 minutes": a wait, said.
fn wait_words(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        1 => "a second".into(),
        s if s < 60 => format!("{s} seconds"),
        60..=119 => "a minute".into(),
        s => format!("{} minutes", s / 60),
    }
}

/// How many devices connected before are remembered.
const KNOWN_MAX: usize = 20;

/// Whether a connection of this kind is a phone or iPhone (not the computer or a server).
pub(super) fn is_phone(transport: &str) -> bool {
    matches!(transport, "adb" | "mtp" | "iphone")
}

/// What a device is known again by: its USB serial number, else the adb serial or iPhone UDID
/// in its USB place. None for one that can't be told again: an MTP device without a serial
/// number (its place is the USB port), or adb over Wi-Fi (kept in the Wi-Fi list instead).
pub(super) fn device_key(serial: Option<&str>, usb: Option<&str>) -> Option<String> {
    let usb = usb?;
    if usb.strip_prefix("adb:").is_some_and(|a| a.contains(':')) {
        return None;
    }
    serial
        .filter(|s| !s.is_empty())
        .or_else(|| usb.strip_prefix("adb:"))
        .or_else(|| usb.strip_prefix("iphone:"))
        .map(str::to_string)
}

/// The most folders followed by the system at once: each holds a descriptor on a Mac, where a
/// program may have only 256.
const FOLLOWED_MAX: usize = 64;

/// A burst of changes is taken once: after a quiet moment, or a longest wait.
fn debounced() -> Debounce {
    Debounce::new(
        Duration::from_millis(400),
        Duration::from_secs(3),
        Instant::now(),
    )
}

/// Until `rx` closes or `each` is false: `each` with the folders `rx` says changed, as `by`
/// gathers them.
async fn gathered(
    mut rx: futures::channel::mpsc::UnboundedReceiver<Vec<String>>,
    mut by: Debounce,
    cx: &mut gpui::AsyncApp,
    mut each: impl FnMut(Changed, &mut gpui::AsyncApp) -> bool,
) {
    use futures::{FutureExt, StreamExt};
    loop {
        let more = match by.wait(Instant::now()) {
            None => rx.next().await.map(Some),
            Some(wait) if wait.is_zero() => Some(None),
            Some(wait) => futures::select! {
                more = rx.next().fuse() => more.map(Some),
                _ = cx.background_executor().timer(wait).fuse() => Some(None),
            },
        };
        match more {
            None => break,
            Some(Some(dirs)) => by.push(dirs, Instant::now()),
            Some(None) => {}
        }
        if let Some(changed) = by.take(Instant::now())
            && !each(changed, cx)
        {
            break;
        }
    }
}

/// How many times in all a watcher that stopped is started again.
const RESTARTS: u8 = 5;

enum Heard {
    Changed(Watcher),
    /// A device came on USB: its serial number, and when.
    Plugged(Option<String>, Instant),
    /// The watcher's thread ended (or it never started), as what it called was dropped.
    Stopped(Watcher),
}

/// Sends `Stopped` when dropped: with the closure a watcher's thread holds, when that ends.
struct Stops(futures::channel::mpsc::UnboundedSender<Heard>, Watcher);

impl Drop for Stops {
    fn drop(&mut self) {
        let _ = self.0.unbounded_send(Heard::Stopped(self.1));
    }
}

/// Starts following `w`, its news sent on `tx`; false when it can't be followed here.
fn start(w: Watcher, tx: &futures::channel::mpsc::UnboundedSender<Heard>) -> bool {
    let stops = Stops(tx.clone(), w);
    let changed = move || {
        let _ = stops.0.unbounded_send(Heard::Changed(stops.1));
    };
    match w {
        Watcher::Usb => {
            use ferry_core::devices::usb::Change;
            let tx = tx.clone();
            ferry_core::devices::usb::watch(move |change| {
                if let Change::In { serial } = change {
                    let _ = tx.unbounded_send(Heard::Plugged(serial, Instant::now()));
                }
                changed();
            })
        }
        Watcher::Adb => ferry_core::devices::adb::watch(changed),
        Watcher::Mounts => ferry_core::platform::watch_mounts(changed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_connection_is_tried_again_ever_later_up_to_two_minutes() {
        let waits: Vec<u64> = (1..=9).map(|n| retry_after(n).as_secs()).collect();
        assert_eq!(waits, [2, 4, 8, 16, 32, 64, 120, 120, 120]);
        assert_eq!(retry_after(u32::MAX), Duration::from_secs(120));
        assert_eq!(wait_words(Duration::from_secs(8)), "8 seconds");
        assert_eq!(wait_words(Duration::from_secs(120)), "2 minutes");
    }

    #[test]
    fn a_reset_by_ferry_isnt_taken_for_plugging_in() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let mut h = Handled::default();
        assert!(!h.at("a", s(0)));
        h.start("a", s(10));
        assert!(!h.at("a", s(9)), "before it was opened");
        assert!(h.at("a", s(15)), "still being opened");
        assert!(!h.at("b", s(15)), "another phone");
        h.end("a", s(20));
        assert!(h.at("a", s(22)), "told of late");
        assert!(!h.at("a", s(24)), "plugged in while waiting");
        // Opened again before the news of the first time is looked at.
        h.start("a", s(30));
        assert!(h.at("a", s(21)));
        assert!(!h.at("a", s(26)));
    }

    #[test]
    fn a_phone_is_the_same_however_usb_names_it() {
        let udid = "00008110-001A2B3C4D5E801E";
        assert_eq!(
            phone_id(Some(udid), "iphone:x"),
            phone_id(Some("00008110001A2B3C4D5E801E"), "y")
        );
        assert_eq!(phone_id(None, "mtp:1-1"), "mtp:1-1");
        // Its wait stays with it when a reset moves it.
        assert_eq!(
            retry_key("mtp", "1-5", Some("R5CT")),
            retry_key("mtp", "1-7", Some("R5CT"))
        );
        assert_ne!(
            retry_key("mtp", "1-5", None),
            retry_key("mtp", "1-7", Some(""))
        );
    }

    #[test]
    fn a_device_is_known_by_its_serial_however_it_is_connected() {
        let adb = device_key(None, Some("adb:R5CT1234"));
        assert_eq!(adb.as_deref(), Some("R5CT1234"));
        assert_eq!(device_key(Some("R5CT1234"), Some("mtp:1-4")), adb);
        assert_eq!(
            device_key(None, Some("iphone:00008030-ABC")).as_deref(),
            Some("00008030-ABC")
        );
        // Its USB port says nothing about which device it is.
        assert_eq!(device_key(None, Some("mtp:1-4")), None);
        assert_eq!(device_key(Some(""), Some("mtp:1-4")), None);
        // Over Wi-Fi it's in the Wi-Fi list.
        assert_eq!(device_key(None, Some("adb:192.168.1.5:5555")), None);
        assert_eq!(device_key(Some("X"), None), None);
    }

    #[test]
    fn a_watcher_thread_that_ends_says_so() {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Heard>();
        let stops = Stops(tx.clone(), Watcher::Mounts);
        let changed = move || {
            let _ = stops.0.unbounded_send(Heard::Changed(stops.1));
        };
        std::thread::spawn(changed).join().unwrap();
        let mut got = vec![];
        while let Ok(ev) = rx.try_recv() {
            got.push(match ev {
                Heard::Changed(w) => ("changed", w),
                Heard::Stopped(w) => ("stopped", w),
                Heard::Plugged(..) => unreachable!(),
            });
        }
        assert_eq!(
            got,
            [("changed", Watcher::Mounts), ("stopped", Watcher::Mounts)]
        );
    }
}
