//! Wire contract between the `fs` client and the `fsd` daemon.

use std::path::PathBuf;

pub mod attrib;
pub mod code;
pub mod downloaded;
pub mod efu;
pub mod extension;
pub mod ipc_client;
pub mod ipc_protocol;
pub mod password;
#[cfg(feature = "pictures")]
pub mod pictures;
pub mod query_paths;

pub fn default_ipc_path() -> PathBuf {
    #[cfg(windows)]
    return PathBuf::from(r"\\.\pipe\fs");
    #[cfg(not(windows))]
    return PathBuf::from("/tmp/fs.sock");
}
