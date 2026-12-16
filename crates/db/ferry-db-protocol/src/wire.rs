//! What goes over the pipes: one JSON object per line.
//!
//! Ferry writes `{"id": 7, "req": {"op": "tree", "at": ["main"]}}`; the driver answers
//! `{"id": 7, "ok": [...]}` or `{"id": 7, "err": "what went wrong"}`, in whatever order its
//! requests finish. The first request is always `hello`. `cancel` comes while other requests are
//! running and stops them; its reply isn't waited for.

use crate::export::Format;
use crate::{DriverInfo, Edit, Query, TableRef};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Envelope {
    pub id: u64,
    pub req: Request,
}

/// A request, one for each of `Session`'s calls, and two more: `hello` first, and `connect`,
/// which opens the one session a driver's process serves.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Answered with `Hello`, even when the versions differ: Ferry then says which to update.
    Hello {
        version: u32,
    },
    Connect {
        fields: HashMap<String, String>,
        /// Changes are allowed; otherwise the driver makes sure none can be made.
        allow: bool,
    },
    Tree {
        at: Vec<String>,
    },
    Structure {
        table: TableRef,
    },
    Count {
        table: TableRef,
    },
    Open {
        query: Query,
        rows: usize,
    },
    Fetch {
        cursor: u32,
        rows: usize,
    },
    CloseCursor {
        cursor: u32,
    },
    Cell {
        cursor: u32,
        row: u64,
        col: usize,
    },
    Apply {
        cursor: u32,
        edits: Vec<Edit>,
        dry_run: bool,
    },
    /// Writes every row of `query` to the file `to` (a path on the computer, as it writes them).
    Export {
        query: Query,
        format: Format,
        to: String,
    },
    Cancel,
}

/// The answer to `Hello`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Hello {
    pub version: u32,
    pub info: DriverInfo,
}

/// A reply: `ok` holds the call's result (null for none), `err` what went wrong instead.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Reply {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub err: Option<String>,
}

/// What to say when Ferry and a driver speak different versions: which one to update.
pub fn mismatch(title: &str, ferry: u32, driver: u32) -> String {
    let older = if driver < ferry {
        format!("Update the driver “{title}”")
    } else {
        "Update Ferry".to_string()
    };
    format!(
        "Ferry speaks version {ferry} of the database driver protocol, and “{title}” speaks \
         version {driver}. {older}, so the two match."
    )
}
