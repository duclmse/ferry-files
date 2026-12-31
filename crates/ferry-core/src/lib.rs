//! Ferry's backend, used by the app in `crates/ferry-ui`: every place files live (`device`,
//! `local`, `devices`, `servers`), what reads and shows them (`preview`, `books`, `db`), moving
//! them (`transfer`) and the app's state (`state`), and with the `fsd` feature, searching the
//! computer through fsd (`fsd`). Nothing here knows the UI: its commands wrap these functions, run
//! the slow ones off its UI thread and pass progress on as it likes.

pub mod api;
pub mod books;
pub mod code;
pub use ferry_logic::cron;
pub use ferry_logic::encoding;
pub mod db;
pub mod device;
pub mod devices;
pub mod diff;
pub mod dupes;
pub mod files;
pub mod find_in;
pub use ferry_logic::find;
#[cfg(feature = "fsd")]
pub mod fsd;
pub use ferry_logic::fsd_query;
pub use ferry_logic::panes;
pub use ferry_logic::treemap;
pub mod fsd_service;
pub mod git;
pub mod idle;
pub mod import;
pub mod inside;
pub mod local;
pub mod local_history;
pub mod nearby;
pub mod platform;
pub use fs_protocol::pictures::raw;
pub mod preview;
pub mod quick;
pub mod rename;
pub mod safety;
pub mod scripts;
pub mod servers;
pub mod settings;
pub mod similar;
pub mod space;
pub mod state;
pub mod terminal;
pub mod transfer;
pub mod undo;
pub mod walk;

// What the modules take with `use crate::*`, as they did when they were the app's.
#[allow(unused_imports)]
use device::{DevError, Device, Entry, WriteResult};
#[allow(unused_imports)]
use serde::Serialize;
#[allow(unused_imports)]
use std::collections::{HashMap, HashSet};
#[allow(unused_imports)]
use std::sync::atomic::{AtomicU32, Ordering};
#[allow(unused_imports)]
use std::sync::{Arc, Mutex};

/// A device error, in the words the UI shows.
pub fn msg(e: DevError) -> String {
    e.to_string()
}
