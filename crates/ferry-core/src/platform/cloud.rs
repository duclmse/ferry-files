//! Cloud storage kept as folders on the computer: where they are, and which of their files aren't
//! on the disk yet, so that showing a folder downloads nothing.

use super::*;

/// The cloud folders set up on the computer, as (name, app path): macOS's `Library/CloudStorage`
/// (OneDrive, Google Drive, Dropbox, Box…), OneDrive's on Windows, none on Linux. Only their names
/// are read, never what's in them.
pub fn cloud_folders() -> Vec<(String, String)> {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir().map_or_else(Vec::new, |h| clouds_in(&h.join("Library/CloudStorage")))
    }
    #[cfg(windows)]
    {
        // OneDrive's app sets these for each account; the first is one of the other two.
        let mut out: Vec<(String, String)> = vec![];
        for var in ["OneDriveConsumer", "OneDriveCommercial", "OneDrive"] {
            let Some(dir) = std::env::var_os(var).map(PathBuf::from) else {
                continue;
            };
            let (path, name) = (app_path(&dir), dir.file_name());
            let Some(name) = name.map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if dir.is_dir() && !out.iter().any(|(_, p)| p.eq_ignore_ascii_case(&path)) {
                out.push((name, path));
            }
        }
        out
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        vec![]
    }
}

/// The folders in `dir`, named for the sidebar. What each is comes with its name: asking a cloud
/// folder itself can wait on its app.
#[cfg(any(target_os = "macos", test))]
fn clouds_in(dir: &Path) -> Vec<(String, String)> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut found: Vec<(String, String)> = read
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                app_path(&e.path()),
            )
        })
        .filter(|(name, _)| !name.starts_with('.'))
        .collect();
    found.sort();
    let names = cloud_names(&found.iter().map(|f| f.0.as_str()).collect::<Vec<_>>());
    names
        .into_iter()
        .zip(found.into_iter().map(|f| f.1))
        .collect()
}

/// What to call the folders `raw` of CloudStorage, which macOS names "OneDrive-Personal" or
/// "GoogleDrive-someone@example.com": the service, and the account only where two share it.
#[cfg(any(target_os = "macos", test))]
fn cloud_names(raw: &[&str]) -> Vec<String> {
    let split = |n: &str| match n.split_once('-') {
        Some((service, account)) if !service.is_empty() && !account.is_empty() => {
            (service.to_string(), account.to_string())
        }
        _ => (n.to_string(), String::new()),
    };
    raw.iter()
        .map(|n| {
            let (service, account) = split(n);
            let shared = raw.iter().filter(|o| split(o).0 == service).count() > 1;
            let called = if service == "GoogleDrive" {
                "Google Drive"
            } else {
                service.as_str()
            };
            if shared && !account.is_empty() {
                format!("{called} ({account})")
            } else {
                called.to_string()
            }
        })
        .collect()
}

/// Whether the file at the native path `p` is only listed here, its bytes still in the cloud:
/// reading it would download it. Asking reads only its details.
pub fn only_in_cloud(p: &Path) -> bool {
    cfg!(any(target_os = "macos", windows))
        && std::fs::symlink_metadata(p).is_ok_and(|m| says_only_in_cloud(&m))
}

/// The same, of a file whose own details (`symlink_metadata`) are at hand.
pub fn says_only_in_cloud(m: &std::fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        flags_say_cloud(m.st_flags())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        flags_say_cloud(m.file_attributes())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = m;
        false
    }
}

/// macOS: SF_DATALESS (sys/stat.h).
#[cfg(target_os = "macos")]
fn flags_say_cloud(flags: u32) -> bool {
    flags & 0x4000_0000 != 0
}

/// Windows: FILE_ATTRIBUTE_OFFLINE, RECALL_ON_OPEN or RECALL_ON_DATA_ACCESS.
#[cfg(windows)]
fn flags_say_cloud(attributes: u32) -> bool {
    attributes & (0x1000 | 0x4_0000 | 0x40_0000) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_folders_are_named_by_their_service() {
        assert_eq!(
            cloud_names(&["Box-Box", "Dropbox", "GoogleDrive-a@example.com"]),
            ["Box", "Dropbox", "Google Drive"]
        );
        // Two accounts of one are told apart.
        assert_eq!(
            cloud_names(&["OneDrive-Personal", "OneDrive-Work-Ltd"]),
            ["OneDrive (Personal)", "OneDrive (Work-Ltd)"]
        );
        assert_eq!(cloud_names(&["-x", "y-"]), ["-x", "y-"]);
    }

    #[test]
    fn only_folders_are_cloud_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("OneDrive-Personal")).unwrap();
        std::fs::create_dir(dir.path().join(".hidden")).unwrap();
        std::fs::write(dir.path().join("Icon"), b"").unwrap();
        let got = clouds_in(dir.path());
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].0, "OneDrive");
        assert!(got[0].1.ends_with("/OneDrive-Personal"), "{got:?}");
        assert!(clouds_in(&dir.path().join("nope")).is_empty());
    }

    #[test]
    fn a_file_on_the_disk_isnt_only_in_the_cloud() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.txt");
        std::fs::write(&f, b"here").unwrap();
        assert!(!only_in_cloud(&f));
        assert!(!only_in_cloud(&dir.path().join("nope")));
        #[cfg(target_os = "macos")]
        assert!(flags_say_cloud(0x4000_0020) && !flags_say_cloud(0x20));
        #[cfg(windows)]
        assert!(flags_say_cloud(0x40_0020) && !flags_say_cloud(0x20));
    }
}
