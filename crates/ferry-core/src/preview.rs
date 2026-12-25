//! What the preview shows: ZIP contents, PDF outlines, picture and video info, thumbnails,
//! coloured code, subtitles, files copied to be streamed, and ffmpeg's playback.

pub mod archive;
pub mod colour;
pub mod ffmpeg;
pub mod highlight;
pub mod media;
pub mod packed;
pub mod password;
pub mod pdf;
pub mod pdf_file;
pub mod pdf_outline;
pub mod pdf_pages;
pub mod pdf_shrink;
pub mod pdf_unlock;
pub mod pdf_write;
pub mod pdfium;
pub mod peek;
pub mod photo;
pub mod stream;
pub mod subs;
pub mod text;
pub mod thumbs;
pub mod zipped;

pub use ferry_logic::office;
