//! Having fsd index one of the computer's disks, or stop (the sidebar's menu).

use super::*;
use fs_protocol::ipc_protocol::DaemonInfo;

/// How long adding a disk may take: macOS may ask the user first, and fsd waits for the answer.
const ANSWER: Duration = Duration::from_secs(180);

/// What the menu offers for a disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskIndex {
    /// fsd leaves it out, and can be asked to index it.
    Out,
    /// It was asked for, and can be left out again.
    In,
    /// It's indexed with a folder around it, so there's nothing to choose.
    Within,
}

/// Why a disk couldn't be added.
#[derive(Debug, PartialEq, Eq)]
pub enum DiskRefused {
    /// macOS keeps fsd out of it: only the user can let it in, in System Settings.
    KeptOut,
    Other(String),
}

/// How `disk` stands with an fsd that follows `roots` and was let into `allowed`.
fn stands(disk: &Path, roots: &[String], allowed: &[String], info: &DaemonInfo) -> DiskIndex {
    let is = |p: &String| Path::new(p) == disk;
    if roots.iter().any(is) {
        DiskIndex::In
    } else if info.kept_out.iter().any(is) || !roots.iter().any(|r| disk.starts_with(r)) {
        DiskIndex::Out
    } else if allowed.iter().any(is) && info.full_disk_access != Some(true) {
        DiskIndex::In
    } else {
        DiskIndex::Within
    }
}

/// How the disk at `path` (an app path) stands. None when fsd isn't running or doesn't say.
pub fn disk_index(path: &str) -> Option<DiskIndex> {
    let disk = crate::platform::native(path);
    let ask = async {
        let mut fsd = Client::connect().await.ok()?;
        let Response::Info(info) = fsd.request(Request::Info).await.ok()? else {
            return None;
        };
        let Response::Roots(roots) = fsd.request(Request::Roots).await.ok()? else {
            return None;
        };
        let key = Some("disks.allowed".to_string());
        // An older fsd has no such setting.
        let allowed = match fsd.request(Request::ConfigGet { key }).await {
            Ok(Response::Config(v)) => listed(&v.text),
            _ => Vec::new(),
        };
        Some(stands(&disk, &roots.roots, &allowed, &info))
    };
    in_time(Duration::from_secs(3), ask).ok().flatten()
}

/// A TOML list of paths as fsd gives a setting's value.
fn listed(value: &str) -> Vec<String> {
    let Ok(doc) = format!("v = {}", value.trim()).parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let list = doc.get("v").and_then(|v| v.as_array());
    list.into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect()
}

/// Has fsd index the disk at `path` (an app path), in the background once this returns.
pub fn index_disk(path: &str) -> Result<(), DiskRefused> {
    let path = crate::platform::native(path).to_string_lossy().into_owned();
    let ask = async {
        let other = |e| DiskRefused::Other(said(e));
        let mut fsd = IpcClient::connect(&ipc_path()).await.map_err(other)?;
        match fsd.request(Request::WatchAdd { path }).await {
            Ok(_) => Ok(()),
            Err(IpcClientError::DaemonError { code, .. }) if code == "KEPT_OUT" => {
                Err(DiskRefused::KeptOut)
            }
            Err(e) => Err(other(e)),
        }
    };
    in_time(ANSWER, ask).unwrap_or_else(|e| Err(DiskRefused::Other(e)))
}

/// Has fsd stop indexing the disk at `path` (an app path). With `forget` its files leave the
/// searches too; otherwise they stay as they were.
pub fn leave_disk(path: &str, forget: bool) -> Result<(), String> {
    let path = crate::platform::native(path).to_string_lossy().into_owned();
    let ask = async {
        let mut fsd = Client::connect().await.map_err(said)?;
        fsd.request(Request::WatchRemove { path, forget }).await?;
        Ok(())
    };
    in_time(Duration::from_secs(30), ask).unwrap_or_else(Err)
}

fn in_time<T>(time: Duration, ask: impl Future<Output = T>) -> Result<T, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async { tokio::time::timeout(time, ask).await })
        .map_err(|_| "Ferry Service took too long to answer.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_is_offered_by_how_fsd_has_it() {
        let paths = |p: &[&str]| p.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        let state = |roots: &[&str], allowed: &[&str], kept_out: &[&str], access| {
            let info = DaemonInfo {
                kept_out: paths(kept_out),
                full_disk_access: access,
                ..Default::default()
            };
            let usb = Path::new("/Volumes/USB");
            stands(usb, &paths(roots), &paths(allowed), &info)
        };
        let usb = ["/Volumes/USB"];
        assert_eq!(state(&["/Users/me"], &[], &[], None), DiskIndex::Out);
        assert_eq!(state(&["/Volumes/USB 1"], &[], &[], None), DiskIndex::Out);
        assert_eq!(state(&usb, &[], &[], None), DiskIndex::In);
        assert_eq!(state(&["/"], &[], &usb, Some(false)), DiskIndex::Out);
        assert_eq!(state(&["/"], &usb, &[], Some(false)), DiskIndex::In);
        // With Full Disk Access it's indexed whether on the list or not.
        assert_eq!(state(&["/"], &usb, &[], Some(true)), DiskIndex::Within);
        assert_eq!(state(&["/"], &[], &[], None), DiskIndex::Within);
    }

    #[test]
    fn fsds_list_of_disks_is_read() {
        assert_eq!(
            listed("['/Volumes/A', \"/Volumes/B's\"]\n"),
            ["/Volumes/A", "/Volumes/B's"]
        );
        assert!(listed("[]").is_empty());
        assert!(listed("what").is_empty());
    }
}
