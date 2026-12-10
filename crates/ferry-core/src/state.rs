//! What the backend holds while the app runs: the connected devices and servers, open books and
//! databases, the folders shown and the transfers running. Each UI keeps one (`AppState`) and
//! hands its commands the device a call names (`source`).

use crate::books::epub::Book;
use crate::db;
use crate::device::Device;
use crate::devices;
use crate::local;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};

/// A connected device.
pub struct Conn {
    pub dev: Arc<Device>,
    /// What it is on USB ("adb:SERIAL" or "mtp:BUS-DEV"), so it isn't offered or connected twice.
    pub usb: Option<String>,
    /// The USB serial number, the same over adb and MTP: one phone isn't connected both ways.
    pub serial: Option<String>,
}

pub struct AppState {
    /// Connected devices by id ("d1", "d2", ...). Several can be connected at once.
    pub devs: Mutex<HashMap<String, Conn>>,
    pub next_dev: AtomicU32,
    /// The computer's own files, always available.
    pub pc: Arc<Device>,
    /// Open EPUBs by id. protocol.rs serves their files to the chapter view.
    pub books: Mutex<HashMap<u32, Book>>,
    pub next_book: AtomicU32,
    /// Where each open book came from ("device" or "pc"), so it's saved back there.
    pub book_src: Mutex<HashMap<u32, String>>,
    /// The device and folder each pane is showing. Thumbnails for other device folders aren't made.
    pub viewing: Mutex<HashMap<u32, (String, String)>>,
    /// Held while a thumbnail is being made, so they're made one at a time.
    pub thumb_lock: Mutex<()>,
    /// Cancel flags of running transfers, by job number (chosen by the frontend).
    pub jobs: Mutex<HashMap<u32, Arc<std::sync::atomic::AtomicBool>>>,
    /// Connected devices not on USB at the last look, by id: gone at the second (see `devices`).
    pub missing: Mutex<HashSet<String>>,
    /// Open database sessions (the Databases view).
    pub dbs: db::Sessions,
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            devs: Mutex::default(),
            next_dev: AtomicU32::new(1),
            pc: Arc::new(Device::new(Box::new(local::Local))),
            books: Mutex::default(),
            next_book: AtomicU32::default(),
            book_src: Mutex::default(),
            viewing: Mutex::default(),
            thumb_lock: Mutex::default(),
            jobs: Mutex::default(),
            missing: Mutex::default(),
            dbs: db::Sessions::default(),
        }
    }
}

impl AppState {
    /// The files to work on: "pc" for the computer's own, or a connected device's id.
    pub fn source(&self, src: Option<&str>) -> Result<Arc<Device>, String> {
        match src {
            // "mac" is the computer's old name, which scripts may still use.
            Some("pc" | "mac") => Ok(self.pc.clone()),
            Some(id) => self
                .devs()
                .get(id)
                .map(|c| c.dev.clone())
                .ok_or_else(|| "That device isn't connected any more.".to_string()),
            None => Err("No device given.".into()),
        }
    }

    pub fn devs(&self) -> std::sync::MutexGuard<'_, HashMap<String, Conn>> {
        self.devs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Lets go of every connected device, for quitting: an MTP phone's session is closed only
    /// when its device is dropped, and quitting doesn't drop the app's state. Transfers are
    /// cancelled too, and what still uses a device gets up to 10 seconds to let go of it (a phone
    /// that stopped answering may never let go).
    pub fn close_all(&self) {
        devices::mtp::stop_copies();
        for cancel in self.jobs.lock().unwrap_or_else(|e| e.into_inner()).values() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let devs: Vec<Arc<Device>> = self.devs().drain().map(|(_, c)| c.dev).collect();
        let_go(devs, std::time::Duration::from_secs(10));
    }

    /// Disconnects the devices `ids`, and returns once they're let go of (an MTP phone's session
    /// closed, so it can be opened again at once), or after 5 seconds of something still using
    /// one. Their file copies stop; a transfer using one fails at its next file.
    pub fn close(&self, ids: &[String]) {
        let devs: Vec<Arc<Device>> = {
            let mut all = self.devs();
            ids.iter()
                .filter_map(|id| all.remove(id))
                .map(|c| c.dev)
                .collect()
        };
        self.viewing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, (s, _)| !ids.contains(s));
        self.missing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|id| !ids.contains(id));
        let_go(devs, std::time::Duration::from_secs(5));
    }

    pub fn is_viewing(&self, src: &str, dir: &str) -> bool {
        self.viewing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .any(|(s, d)| s == src && d == dir)
    }
}

/// Stops `devs`' copies and waits up to `within` for whatever else uses them to finish, so
/// they're dropped (and MTP sessions closed) here. One still in use after that is dropped by its
/// last user.
pub fn let_go(mut devs: Vec<Arc<Device>>, within: std::time::Duration) {
    for d in &devs {
        d.stop();
    }
    let until = std::time::Instant::now() + within;
    while devs.iter().any(|d| Arc::strong_count(d) > 1) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    devs.clear();
}
