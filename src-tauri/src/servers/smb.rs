//! The commands for SMB and NFS shares; the code that talks to it is ferry-core's (`servers::smb`).

pub(crate) use ferry_core::servers::smb::*;

#[allow(unused_imports)]
use crate::devices::connect;
use crate::*;

/// All the network shares mounted now, those that are one of `shares` with that address; the
/// others (mounted outside the app) as the system names them.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn smb_mounts(shares: Vec<String>) -> Result<Vec<SmbMount>, String> {
    blocking(move || Ok(name_mounts(&shares, mounted()))).await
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
    blocking(move || {
        let nfs = is_nfs(&share);
        let share = if nfs {
            nfs_url(&share)?
        } else {
            share_url(&share)?
        };
        if let Some(path) = mounted_at(&share, &mounted()) {
            return Ok(SmbMount { share, path });
        }
        let user = user
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty() && !nfs);
        let password = secret
            .as_deref()
            .and_then(crate::servers::secrets::get)
            .unwrap_or_default();
        let domain = domain.unwrap_or_default();
        let login = user.as_deref().map(|user| crate::platform::SmbLogin {
            user,
            domain: domain.trim(),
            password: &password,
        });
        crate::platform::smb_mount(&share, login.as_ref())?;
        // The system may take a moment to show it.
        for _ in 0..20 {
            if let Some(path) = mounted_at(&share, &mounted()) {
                return Ok(SmbMount { share, path });
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        Err(format!(
            "{share} was mounted, but the app can't find where."
        ))
    })
    .await
}

/// Unmounts the network share mounted at `path`.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn smb_unmount(path: String) -> Result<(), String> {
    blocking(move || {
        if !mounted().iter().any(|m| m.path == path) {
            return Err(format!("{path} isn't a network share."));
        }
        crate::platform::smb_unmount(&path)
    })
    .await
}
