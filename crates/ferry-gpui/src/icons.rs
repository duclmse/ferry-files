//! The icons, as 16×16 line drawings in the style of the web view's (`src/app/icons.rs`), served
//! to GPUI's SVG renderer by name. GPUI draws an SVG as a mask in the element's text colour.

use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

#[derive(Clone, Copy)]
pub enum Icon {
    Back,
    Forward,
    Up,
    Refresh,
    Folder,
    File,
    Drive,
}

impl Icon {
    pub fn path(self) -> &'static str {
        match self {
            Icon::Back => "icons/back.svg",
            Icon::Forward => "icons/forward.svg",
            Icon::Up => "icons/up.svg",
            Icon::Refresh => "icons/refresh.svg",
            Icon::Folder => "icons/folder.svg",
            Icon::File => "icons/file.svg",
            Icon::Drive => "icons/drive.svg",
        }
    }
}

macro_rules! drawing {
    ($($body:literal)*) => {
        concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">"##,
            $($body,)*
            "</svg>"
        )
    };
}

const BACK: &str = drawing!(r#"<path d="M10 3 5 8l5 5"/>"#);
const FORWARD: &str = drawing!(r#"<path d="m6 3 5 5-5 5"/>"#);
const UP: &str = drawing!(r#"<path d="M8 13V3M3.5 7.5 8 3l4.5 4.5"/>"#);
const REFRESH: &str = drawing!(
    r#"<path d="M13 8a5 5 0 1 1-1.5-3.5"/>"#
    r#"<path d="M13 2.5v3h-3"/>"#
);
const FOLDER: &str = drawing!(r#"<path d="M1.5 4.5v8h13v-7H8L6.5 3.5h-5z"/>"#);
const FILE: &str = drawing!(
    r#"<path d="M3.5 1.5h6l3 3v10h-9z"/>"#
    r#"<path d="M9.5 1.5v3h3"/>"#
);
const DRIVE: &str = drawing!(
    r#"<rect x="1.5" y="5" width="13" height="6" rx="1.5"/>"#
    r#"<path d="M11 8h.5"/>"#
);

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let body = match path {
            "icons/back.svg" => BACK,
            "icons/forward.svg" => FORWARD,
            "icons/up.svg" => UP,
            "icons/refresh.svg" => REFRESH,
            "icons/folder.svg" => FOLDER,
            "icons/file.svg" => FILE,
            "icons/drive.svg" => DRIVE,
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(body.as_bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok([
            Icon::Back,
            Icon::Forward,
            Icon::Up,
            Icon::Refresh,
            Icon::Folder,
            Icon::File,
            Icon::Drive,
        ]
        .into_iter()
        .map(Icon::path)
        .filter(|p| p.starts_with(path))
        .map(SharedString::from)
        .collect())
    }
}
