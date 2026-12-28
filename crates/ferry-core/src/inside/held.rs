//! ZIPs on this computer kept open while files are copied out of them: each file then takes one
//! read of its own, rather than asking after the ZIP and opening it again. Anything out of the
//! ordinary gives None, and the usual way (`Device::read`, `Device::read_to`) says what's wrong.

use super::{Tree, is_inside, opened, split};
use crate::device::Device;
use crate::preview::archive::{self, zipped};
use crate::preview::password;
use ferry_zip::Zip;
use std::fs::File;
use std::io::Read;
use std::sync::{Arc, Mutex};

/// The ZIPs, each open once for every thread that reads it at the same time. They're closed when
/// this is dropped: Windows can't replace a file that's open.
#[derive(Default)]
pub(crate) struct Held(Mutex<Vec<One>>);

struct One {
    archive: String,
    tree: Arc<Tree>,
    zip: Zip<File>,
}

impl One {
    fn open(dev: &Device, archive: &str) -> Option<One> {
        let (st, tree) = opened(dev, archive).ok()?;
        Some(One {
            archive: archive.to_string(),
            tree,
            zip: zipped::held(dev, archive, st.size)?,
        })
    }

    /// Which entry the file `inner` is.
    fn find(&self, inner: &str) -> Option<usize> {
        let item = self.tree.all.get(inner).filter(|i| !i.dir)?;
        self.zip.find(&item.packed_as)
    }
}

impl Held {
    /// Whether the file at `path` is in a ZIP that can be held.
    pub(crate) fn takes(dev: &Device, path: &str) -> bool {
        dev.kind() == "pc"
            && split(path)
                .is_some_and(|(zip, _)| !archive::packed::only_read(zip) && !is_inside(zip))
    }

    /// Runs `f` on the ZIP the file at `path` is in, and which entry the file is.
    fn with<T>(
        &self,
        dev: &Device,
        path: &str,
        f: impl FnOnce(&mut Zip<File>, usize) -> Option<T>,
    ) -> Option<T> {
        if !Held::takes(dev, path) {
            return None;
        }
        let (archive, inner) = split(path)?;
        let zips = || self.0.lock().unwrap_or_else(|e| e.into_inner());
        let free = {
            let mut zips = zips();
            let at = zips.iter().position(|z| z.archive == archive);
            at.map(|i| zips.swap_remove(i))
        };
        let mut one = match free {
            Some(one) => one,
            None => One::open(dev, archive)?,
        };
        let got = one.find(inner).and_then(|i| f(&mut one.zip, i));
        zips().push(one);
        got
    }

    /// The file at `path` whole and checked, if it's no more than `max` bytes.
    pub(crate) fn read(&self, dev: &Device, path: &str, max: u64) -> Option<Vec<u8>> {
        self.with(dev, path, |zip, i| zip.read(i, max).ok())
    }

    /// Runs `f` on the file at `path`, unpacked as it's read and checked at its end.
    pub(crate) fn unpack<T>(
        &self,
        dev: &Device,
        path: &str,
        f: impl FnOnce(&mut dyn Read) -> T,
    ) -> Option<T> {
        let (archive, inner) = split(path)?;
        password::with(dev, archive, || {
            self.with(dev, path, |zip, i| {
                let mut from = archive::reader(zip, i, inner).ok()?;
                Some(f(&mut from))
            })
        })
    }
}
