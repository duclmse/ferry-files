//! What Ferry's database drivers give and take (docs/DB_BROWSER_PLAN.md), shared by the
//! built-in drivers, the client Ferry runs an extension driver with, and the SDK an extension is
//! written with.
//!
//! An extension is an executable named `ferry-db-<name>` in Ferry's drivers folder. Ferry starts
//! it as `<exe> serve` and speaks JSON lines with it ([`wire`]): one request per line on its
//! stdin, one reply per line on its stdout, each with the request's id. Stdout carries only the
//! protocol, so the driver's own messages go to stderr, which Ferry logs. Stdin closing means
//! shut down. An extension implements [`Driver`] and [`Session`] and calls [`serve`]; Ferry
//! talks to it with [`Client`].

mod client;
pub mod export;
mod serve;
mod types;
pub mod wire;

pub use client::Client;
pub use serve::{serve, serve_on, Driver, Session};
pub use types::*;

/// The protocol's version. It changes whenever what's on the wire does, and a driver and Ferry
/// talk only when theirs are the same.
pub const PROTOCOL_VERSION: u32 = 1;

pub type Result<T> = std::result::Result<T, String>;
