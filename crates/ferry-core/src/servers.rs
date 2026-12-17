//! Servers as drives: SFTP, SMB and NFS, WebDAV, FTP, S3, Everything and fsd, and the passwords kept
//! for them in the system's keychain.

pub mod conns;
pub mod everything;
#[cfg(feature = "grpc")]
pub mod fsd_grpc;
pub mod fsd_remote;
pub mod ftp;
pub mod s3;
pub mod secrets;
pub mod sftp;
pub mod smb;
mod tls;
pub mod web;
pub mod webdav;

use crate::device::Device;

/// Adds `dev` to the connected devices as `usb` (how a connection is found again), unless one is
/// already there: then `taken` says why not.
fn add_new(
    st: &crate::state::AppState,
    dev: Device,
    usb: String,
    taken: String,
) -> std::result::Result<crate::devices::connect::Info, String> {
    let usb = Some(usb);
    if st.devs().values().any(|c| c.usb == usb) {
        return Err(taken);
    }
    Ok(crate::devices::connect::add(st, dev, usb, None))
}
