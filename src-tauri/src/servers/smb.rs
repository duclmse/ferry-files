//! The commands for SMB and NFS shares; the code that talks to it is ferry-core's (`servers::smb`).

pub(crate) use ferry_core::servers::smb::*;

use crate::*;

/// All the network shares mounted now, those that are one of `shares` with that address; the
/// others (mounted outside the app) as the system names them.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn smb_mounts(shares: Vec<String>) -> Result<Vec<SmbMount>, String> {
    blocking(move || Ok(mounts(&shares))).await
}

/// Mounts `share` ("smb://..." or "nfs://...", when it isn't already) and says where. With
/// `user`, logs in to an SMB share as that user (in `domain`, if given) with the password saved
/// for connection `secret`.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn smb_mount(
    share: String,
    user: Option<String>,
    domain: Option<String>,
    secret: Option<String>,
) -> Result<SmbMount, String> {
    blocking(move || mount(&share, user, domain, secret)).await
}

/// Unmounts the network share mounted at `path`.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn smb_unmount(path: String) -> Result<(), String> {
    blocking(move || unmount(&path)).await
}
