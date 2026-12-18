//! The disks fsd has met (`[disks] watch_new`, `daemon/disks.rs`), each by
//! where it mounted and by the identity of its volume, kept in
//! `data_dir/disks_seen`.
//!
//! A watch path that is one of these disks is there only while that same
//! disk is mounted on it (`DiskBook::here`): an empty mount folder, or
//! another disk that took its place, is offline, so a crawl or catch-up
//! doesn't sweep the disk's entries away for what it finds there instead.
//!
//! A volume's identity: on macOS its volume UUID (APFS, HFS+, exFAT and FAT
//! all have one), on Linux its filesystem UUID (`/dev/disk/by-uuid`), on
//! Windows its volume GUID (`\\?\Volume{…}\`), which stays with the volume
//! whatever letter it gets on this computer. None where there is none (a
//! filesystem without a UUID): such a disk is known by its path alone.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

const FILE: &str = "disks_seen";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    /// Where it was mounted when last met.
    pub path: PathBuf,
    pub id: Option<String>,
}

pub struct DiskBook {
    file: PathBuf,
    disks: Mutex<Vec<Disk>>,
}

/// One book per data folder: the crawler, the watch-path follower and the
/// disk follower of one daemon share it.
static BOOKS: LazyLock<Mutex<HashMap<PathBuf, Arc<DiskBook>>>> = LazyLock::new(Default::default);

/// The book of the daemon whose data folder is `data_dir`, read from its file
/// the first time.
pub fn book(data_dir: &Path) -> Arc<DiskBook> {
    let mut books = BOOKS.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(books.entry(data_dir.to_path_buf()).or_insert_with(|| {
        let file = data_dir.join(FILE);
        let disks = read(&file);
        Arc::new(DiskBook {
            file,
            disks: Mutex::new(disks),
        })
    }))
}

impl DiskBook {
    pub fn disks(&self) -> Vec<Disk> {
        self.lock().clone()
    }

    /// Changes the disks met with `f`, and writes them to the file when they
    /// changed.
    pub fn change<T>(&self, f: impl FnOnce(&mut Vec<Disk>) -> T) -> std::io::Result<T> {
        let mut disks = self.lock();
        let before = disks.clone();
        let out = f(&mut disks);
        if *disks != before {
            write(&self.file, &disks)?;
        }
        Ok(out)
    }

    /// Whether the watch path `root` can be read as itself: a folder, and,
    /// when a disk met was mounted there, that disk. Blocking: it may ask
    /// the volume.
    pub fn here(&self, root: &Path) -> bool {
        if !root.is_dir() {
            return false;
        }
        let expected = self
            .lock()
            .iter()
            .find(|d| d.path == root)
            .and_then(|d| d.id.clone());
        match expected {
            None => true,
            Some(id) => volume_id(root).as_deref() == Some(id.as_str()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Disk>> {
        self.disks.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A line per disk: its path, then a tab and its identity when it has one.
/// A line without a tab (written before identities were kept) has none.
fn read(file: &Path) -> Vec<Disk> {
    std::fs::read_to_string(file)
        .map(|t| {
            t.lines()
                .filter(|l| !l.is_empty())
                .map(|l| match l.rsplit_once('\t') {
                    Some((path, id)) => Disk {
                        path: PathBuf::from(path),
                        id: Some(id.to_owned()).filter(|i| !i.is_empty()),
                    },
                    None => Disk {
                        path: PathBuf::from(l),
                        id: None,
                    },
                })
                .collect()
        })
        .unwrap_or_default()
}

fn write(file: &Path, disks: &[Disk]) -> std::io::Result<()> {
    let mut text = String::new();
    for d in disks {
        text.push_str(&d.path.to_string_lossy());
        if let Some(id) = &d.id {
            text.push('\t');
            text.push_str(id);
        }
        text.push('\n');
    }
    std::fs::write(file, text)
}

/// The identity of the volume mounted at `path`, or holding it. Blocking.
pub fn volume_id(path: &Path) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        mac_volume_uuid(path)
    }
    #[cfg(target_os = "linux")]
    {
        let mounts = std::fs::read_to_string("/proc/self/mounts").ok()?;
        let dev = device_of(&mounts, &path.canonicalize().ok()?)?;
        let dev = Path::new(&dev).canonicalize().ok()?;
        std::fs::read_dir("/dev/disk/by-uuid")
            .ok()?
            .flatten()
            .find(|e| e.path().canonicalize().is_ok_and(|d| d == dev))
            .map(|e| e.file_name().to_string_lossy().into_owned())
    }
    #[cfg(windows)]
    {
        windows_volume_guid(path)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = path;
        None
    }
}

#[cfg(target_os = "macos")]
fn mac_volume_uuid(path: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;
    // getattrlist packs its answer to 4 bytes: the length, then the UUID.
    #[repr(C, packed(4))]
    struct Answer {
        len: u32,
        uuid: [u8; 16],
    }
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: getattrlist fills `out`, whose size it is told, for a path
    // that is a valid C string.
    let (r, uuid) = unsafe {
        let mut want: libc::attrlist = std::mem::zeroed();
        want.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
        want.volattr = libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID;
        let mut out: Answer = std::mem::zeroed();
        let r = libc::getattrlist(
            c.as_ptr(),
            (&mut want as *mut libc::attrlist).cast(),
            (&mut out as *mut Answer).cast(),
            std::mem::size_of::<Answer>(),
            0,
        );
        (r, out.uuid)
    };
    if r != 0 || uuid == [0; 16] {
        return None;
    }
    let hex: String = uuid.iter().map(|b| format!("{b:02X}")).collect();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// The device of the mount holding `path` (canonical) in a mount table: the
/// longest mount point above it, the last one when several are stacked.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn device_of(mounts: &str, path: &Path) -> Option<String> {
    mounts
        .lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            Some((f.next()?, PathBuf::from(unescape_mount(f.next()?))))
        })
        .filter(|(_, at)| path.starts_with(at))
        .max_by_key(|(_, at)| at.as_os_str().len())
        .map(|(dev, _)| dev.to_owned())
        .filter(|dev| dev.starts_with("/dev/"))
}

/// A mount point as the mount table writes it: space, tab, newline and
/// backslash as three octal digits after a backslash.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            let n = (b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0');
            out.push(n);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(windows)]
fn windows_volume_guid(path: &Path) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    };
    let wide: Vec<u16> = path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut root = [0u16; 1024];
    let mut name = [0u16; 64];
    // SAFETY: NUL-ended wide strings and buffers that outlive the calls,
    // whose lengths the slices give.
    unsafe {
        GetVolumePathNameW(PCWSTR(wide.as_ptr()), &mut root).ok()?;
        GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut name).ok()?;
    }
    let len = name.iter().position(|&c| c == 0)?;
    String::from_utf16(&name[..len])
        .ok()
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disks_keep_their_identity_between_runs_and_older_lines_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::fs::write(&file, "/Volumes/Old\n").unwrap();
        let disks = read(&file);
        assert_eq!(
            disks,
            [Disk {
                path: "/Volumes/Old".into(),
                id: None
            }]
        );
        let disks = vec![
            Disk {
                path: "/Volumes/My Photos".into(),
                id: Some("C9F069ED-0DB6-4AF1-A37E-F22A79DD8454".into()),
            },
            Disk {
                path: "E:\\".into(),
                id: Some("\\\\?\\Volume{0b3c5f1e-1111-2222-3333-444455556666}\\".into()),
            },
            Disk {
                path: "/media/me/NOUUID".into(),
                id: None,
            },
        ];
        write(&file, &disks).unwrap();
        assert_eq!(read(&file), disks);
    }

    #[test]
    fn a_folder_is_here_unless_another_disk_holds_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let root = dir.path().join("disk");
        std::fs::create_dir(&root).unwrap();
        let b = book(&data);
        assert!(b.here(&root), "a folder no disk was met at");
        assert!(!b.here(&dir.path().join("missing")));
        let mine = volume_id(&root);
        b.change(|d| {
            d.push(Disk {
                path: root.clone(),
                id: Some("another disk".into()),
            })
        })
        .unwrap();
        assert!(!b.here(&root), "the disk mounted there isn't the one met");
        b.change(|d| d[0].id = mine.clone()).unwrap();
        assert!(b.here(&root), "the disk met is there");
        // Kept in the file, and the same book for the same folder.
        assert_eq!(read(&data.join(FILE)), b.disks());
        assert!(Arc::ptr_eq(&b, &book(&data)));
    }

    #[test]
    fn the_device_is_the_closest_mount_above() {
        let mounts = "\
/dev/sda2 / ext4 rw 0 0
/dev/sdb1 /media/me/My\\040Disk exfat rw 0 0
/dev/sdc1 /media/me/My\\040Disk exfat rw 0 0
tmpfs /media/me/tmp tmpfs rw 0 0
";
        let d = |p: &str| device_of(mounts, Path::new(p));
        assert_eq!(d("/media/me/My Disk/a/b").as_deref(), Some("/dev/sdc1"));
        assert_eq!(d("/home/me").as_deref(), Some("/dev/sda2"));
        assert_eq!(d("/media/me/tmp/x"), None);
        assert_eq!(unescape_mount("a\\134b\\011c\\0"), "a\\b\tc\\0");
    }

    /// On this computer: its startup disk has an identity where the system
    /// gives one, which stays the same.
    #[test]
    fn the_startup_disk_has_one_identity() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let a = volume_id(Path::new(root));
        if cfg!(any(target_os = "macos", windows)) {
            assert!(a.is_some());
        }
        assert_eq!(a, volume_id(Path::new(root)));
    }
}
