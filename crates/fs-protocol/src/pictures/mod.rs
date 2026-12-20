//! Pictures as the similar pictures search sees them, for Ferry and fsd alike: decoded small,
//! turned upright, shrunk to 32×32 gray and hashed. A hash fsd makes for a server's picture is
//! kept in Ferry's cache beside the ones Ferry makes, so both must come from this code, bit for
//! bit; `HOW` names the way, and a change here changes it.

#[cfg(feature = "ai")]
pub mod ai;
#[cfg(feature = "ai")]
pub mod dino;
pub mod exif;
pub mod hash;
pub mod raw;

mod decode;
mod model;

pub use decode::{
    decode, gray, hashed, jpeg_any, jpeg_small, raw_image, resized, upright, Hashed, HOW,
};
pub use hash::{detail, phash, SIDE};
pub use model::Model;
