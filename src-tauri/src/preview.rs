//! The preview's commands: getting a file ready for ffmpeg, and the pop-out video player. What the
//! preview shows is ferry-core's (`preview`).

pub use ferry_core::preview::*;

pub mod ffmpeg;
pub(crate) mod player;
