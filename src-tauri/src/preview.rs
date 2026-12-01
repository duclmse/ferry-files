//! What the preview shows: ZIP contents, PDF outlines, picture and video info, thumbnails,
//! coloured code, subtitles, files copied to be streamed, and the pop-out video player.

pub mod archive;
pub mod colour;
pub(crate) mod ffmpeg;
pub(crate) mod highlight;
pub mod media;
pub mod pdf;
pub mod pdfium;
pub(crate) mod player;
pub(crate) mod stream;
pub(crate) mod subs;
pub mod thumbs;
