//! Phones and tablets: finding, connecting and watching for them. The devices themselves are
//! ferry-core's (`devices`).

pub use ferry_core::devices::*;

pub(crate) mod connect;
pub(crate) mod watch;
pub(crate) mod wifi;
