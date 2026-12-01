//! The computer's usual folders for the sidebar, as app paths (ferry-core's `platform`), so they're
//! the Tauri app's places too. The disks come from `devices::connect::look`, with the phones.

use ferry_core::platform;

pub struct Place {
    pub name: String,
    /// An app path ("/C:/Users/me" on Windows).
    pub path: String,
}

pub fn usual() -> Vec<Place> {
    [
        ("Home", dirs::home_dir()),
        ("Desktop", dirs::desktop_dir()),
        ("Documents", dirs::document_dir()),
        ("Downloads", dirs::download_dir()),
        ("Pictures", dirs::picture_dir()),
        ("Music", dirs::audio_dir()),
        ("Videos", dirs::video_dir()),
    ]
    .into_iter()
    .filter_map(|(name, path)| {
        let path = path.filter(|p| p.is_dir())?;
        Some(Place {
            name: name.into(),
            path: platform::app_path(&path),
        })
    })
    .collect()
}

/// Where a new pane starts: the home folder.
pub fn home() -> String {
    dirs::home_dir()
        .map(|p| platform::app_path(&p))
        .unwrap_or_else(|| "/".into())
}
