//! What a big file in a ZIP is read through as it's written where it goes.

use super::packed::STOPPED;
use std::io::{Error, Read, Result};
use std::sync::atomic::{AtomicBool, Ordering};

/// Reads `from`, telling `moved` of each piece, and hashing it when it's to be checked. What went
/// wrong is kept in `failed`, as the write would call it an error of its own.
pub(super) struct Watched<'a> {
    pub from: &'a mut dyn Read,
    pub name: &'a str,
    pub stop: &'a AtomicBool,
    pub moved: &'a mut dyn FnMut(u64),
    pub hash: Option<blake3::Hasher>,
    pub failed: Option<String>,
}

impl Read for Watched<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            self.failed = Some(STOPPED.into());
            return Err(Error::other(STOPPED));
        }
        let n = self.from.read(buf).map_err(|e| {
            self.failed = Some(crate::preview::archive::zip_error(self.name, e));
            Error::other("The ZIP couldn't be read.")
        })?;
        if let Some(h) = &mut self.hash {
            h.update(&buf[..n]);
        }
        if n > 0 {
            (self.moved)(n as u64);
        }
        Ok(n)
    }
}
