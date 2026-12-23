//! What Ferry's database drivers give and take (docs/databases.md), shared by the built-in drivers,
//! the client Ferry runs an extension driver with, and the SDK an extension is written with.
//!
//! An extension is an executable named `ferry-db-<name>` in Ferry's drivers folder. Ferry starts
//! it as `<exe> serve` and speaks protobuf with it ([`wire`], `proto/driver.proto`): after a
//! one-line greeting that compares versions, length-framed calls on its stdin and replies on its
//! stdout, each with the call's id. Stdout carries only the protocol, so the driver's own messages go to stderr, which Ferry logs. Stdin closing means
//! shut down. An extension implements [`Driver`] and [`Session`] and calls [`serve`]; Ferry
//! talks to it with [`Client`].

mod client;
pub mod export;
pub mod guard;
mod serve;
mod types;
pub mod wire;

pub use client::Client;
pub use serve::{Driver, Session, serve, serve_on};
pub use types::*;

/// The protocol's version. It changes whenever what's on the wire does, and a driver and Ferry
/// talk only when theirs are the same.
pub const PROTOCOL_VERSION: u32 = 2;

/// Through an SSH tunnel, the fields `host` and `port` a driver connects with are the tunnel's end
/// on this computer. These two, then given besides, are the server's own, for a driver that checks
/// its certificate by name.
pub const SSH_HOST: &str = "ssh_host";
pub const SSH_PORT: &str = "ssh_port";

pub type Result<T> = std::result::Result<T, String>;
