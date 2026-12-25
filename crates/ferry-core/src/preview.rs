//! What the preview shows: ZIP contents, PDF outlines, picture and video info, thumbnails,
//! coloured code, subtitles, files copied to be streamed, and ffmpeg's playback.

pub mod archive;
pub mod colour;
pub mod heif;
pub mod highlight;
pub mod media;
pub mod password;
pub mod pdf;
pub mod peek;
pub mod photo;
pub mod text;
pub mod thumbs;

pub use ferry_logic::office;
