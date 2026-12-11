//! Two texts compared line by line, and patches (ferry-logic's `diff`), and a patch's changes
//! made to files on a device (`apply`).

pub use ferry_logic::diff::*;

pub mod apply;
