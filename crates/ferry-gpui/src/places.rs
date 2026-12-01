//! The places listed in the sidebar: the user's usual folders, then the disks, as app paths
//! (ferry-core's `platform`), so they're the Tauri app's places too.

use ferry_core::platform;

pub struct Place {
    pub name: String,
    /// An app path ("/C:/Users/me" on Windows).
    pub path: String,
    pub drive: bool,
}

pub fn list() -> Vec<Place> {
    let usual = [
        ("Home", dirs::home_dir()),
        ("Desktop", dirs::desktop_dir()),
        ("Documents", dirs::document_dir()),
        ("Downloads", dirs::download_dir()),
        ("Pictures", dirs::picture_dir()),
        ("Music", dirs::audio_dir()),
        ("Videos", dirs::video_dir()),
    ];
    let mut out: Vec<Place> = usual
        .into_iter()
        .filter_map(|(name, path)| {
            let path = path.filter(|p| p.is_dir())?;
            Some(Place {
                name: name.into(),
                path: platform::app_path(&path),
                drive: false,
            })
        })
        .collect();
    // Elsewhere than Windows, the disk the system is on isn't one of `drives`: the whole computer.
    if !cfg!(windows) {
        out.push(Place {
            name: platform::COMPUTER.into(),
            path: "/".into(),
            drive: true,
        });
    }
    out.extend(platform::drives().into_iter().map(|(name, path)| Place {
        name,
        path,
        drive: true,
    }));
    out
}
