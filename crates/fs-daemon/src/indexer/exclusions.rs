use std::path::{Path, PathBuf};

use std::sync::{Arc, Mutex, OnceLock};

use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::config::{Config, ExclusionConfig};
use crate::error::{AppError, Result};

/// One automaton for all patterns: matching five `glob::Pattern`s one by
/// one cost 0.83 us per path, the set 0.13 us (1M paths, 5 default rules).
#[derive(Clone)]
pub struct ExclusionEngine {
    set: GlobSet,
    exclude_hidden: bool,
    /// fsd's own folders (`own_dirs`), resolved.
    own: Vec<PathBuf>,
    /// Watch paths' own patterns (`[[watch]] exclude`), each applied only
    /// under its path.
    roots: Vec<(PathBuf, GlobSet)>,
    /// Folders macOS keeps fsd out of (`kept_out_for`).
    kept_out: Vec<PathBuf>,
    /// Second names of folders a watch path reaches by their first
    /// (`aliases_under`): indexed under both, every file there would be in
    /// the index twice.
    aliases: Vec<PathBuf>,
}

/// One pattern as the engine reads it; `config::validate` asks here too, so
/// the two never disagree on what is a pattern.
pub fn parse_glob(pattern: &str) -> std::result::Result<Glob, globset::Error> {
    // globset compares Windows paths with `/` separators and reads
    // `\` there as a literal; the glob crate let `\` match either.
    if cfg!(windows) {
        Glob::new(&pattern.replace('\\', "/"))
    } else {
        Glob::new(pattern)
    }
}

fn glob_set(patterns: &[String]) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(parse_glob(pattern).map_err(|e| AppError::Config(e.to_string()))?);
    }
    builder.build().map_err(|e| AppError::Config(e.to_string()))
}

/// The folders fsd writes to all the time: its index, logs and archive
/// sidecars. Indexed, each write would be an event whose indexing writes
/// again, so an idle daemon would never go idle. Not resolved: see
/// `resolve_own`.
pub fn own_dirs(cfg: &Config) -> Vec<PathBuf> {
    let svc = &cfg.archive_service;
    [
        Some(&cfg.data_dir),
        Some(&cfg.log_dir),
        svc.zidx_dir.as_ref(),
        svc.dzx_dir.as_ref(),
    ]
    .into_iter()
    .flatten()
    .cloned()
    .collect()
}

/// `dirs` as the crawler and the watchers spell paths: absolute, links
/// resolved, and without `\\?\` on Windows, as `config::load` keeps watch
/// paths.
fn resolve_own(dirs: &[PathBuf]) -> Vec<PathBuf> {
    dirs.iter()
        .filter_map(|d| {
            let d = std::path::absolute(d).ok()?;
            Some(match d.canonicalize() {
                Ok(c) if cfg!(windows) => crate::config::without_verbatim(c),
                Ok(c) => c,
                Err(_) => d,
            })
        })
        .collect()
}

/// What the user's settings leave out: the patterns, hidden files, and each
/// watch path's own patterns. Kept with the index (`SkipList::META`), so a
/// change made while fsd was stopped is followed when it starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkipList {
    pub patterns: Vec<String>,
    pub hidden: bool,
    pub roots: Vec<(PathBuf, Vec<String>)>,
}

impl SkipList {
    /// The store's meta key for the list last applied to it.
    pub const META: &'static str = "skip_list";

    pub fn of(cfg: &Config) -> Self {
        Self {
            patterns: cfg.exclusions.path_patterns.clone(),
            hidden: cfg.exclusions.exclude_hidden,
            roots: cfg
                .watch
                .iter()
                .filter(|r| !r.exclude.is_empty())
                .map(|r| (r.path.clone(), r.exclude.clone()))
                .collect(),
        }
    }

    /// Whether going from this list to `next` may let in something this one
    /// left out: a pattern dropped, hidden files let in. A pattern edited
    /// counts as dropped and added.
    pub fn lets_in(&self, next: &SkipList) -> bool {
        let dropped = |had: &[String], has: &[String]| had.iter().any(|p| !has.contains(p));
        (self.hidden && !next.hidden)
            || dropped(&self.patterns, &next.patterns)
            || self.roots.iter().any(|(root, had)| {
                let has = next
                    .roots
                    .iter()
                    .find(|(r, _)| r == root)
                    .map_or(&[][..], |(_, p)| p.as_slice());
                dropped(had, has)
            })
    }

    /// An engine for this list alone, without fsd's own folders.
    pub fn engine(&self) -> Result<ExclusionEngine> {
        let mut engine = ExclusionEngine::new(&ExclusionConfig {
            path_patterns: self.patterns.clone(),
            exclude_hidden: self.hidden,
            ..ExclusionConfig::default()
        })?;
        for (root, patterns) in &self.roots {
            engine.roots.push((root.clone(), glob_set(patterns)?));
        }
        Ok(engine)
    }
}

impl ExclusionEngine {
    pub fn new(cfg: &ExclusionConfig) -> Result<Self> {
        Ok(Self {
            set: glob_set(&cfg.path_patterns)?,
            exclude_hidden: cfg.exclude_hidden,
            own: Vec::new(),
            roots: Vec::new(),
            kept_out: Vec::new(),
            aliases: Vec::new(),
        })
    }

    /// The engine for the daemon's config: its patterns, each watch path's
    /// own patterns under it, and fsd's own folders (`own_dirs`) kept out.
    pub fn for_config(cfg: &Config) -> Result<Self> {
        let mut engine = Self::new(&cfg.exclusions)?;
        engine.own = resolve_own(&own_dirs(cfg));
        engine.kept_out = kept_out_for(cfg);
        engine.aliases = aliases_under(&cfg.watch_paths, firmlinks());
        for r in cfg.watch.iter().filter(|r| !r.exclude.is_empty()) {
            engine.roots.push((r.path.clone(), glob_set(&r.exclude)?));
        }
        Ok(engine)
    }

    /// `for_config`, built once and reused until the patterns or folders
    /// change; watcher events ask for it per batch.
    pub fn shared(cfg: &Config) -> Result<Arc<Self>> {
        type Key = (
            Vec<String>,
            bool,
            Vec<PathBuf>,
            Vec<(PathBuf, Vec<String>)>,
            Vec<PathBuf>,
            Vec<PathBuf>,
        );
        static CACHE: Mutex<Option<(Key, Arc<ExclusionEngine>)>> = Mutex::new(None);
        let key = (
            cfg.exclusions.path_patterns.clone(),
            cfg.exclusions.exclude_hidden,
            own_dirs(cfg),
            cfg.watch
                .iter()
                .map(|r| (r.path.clone(), r.exclude.clone()))
                .collect(),
            cfg.watch_paths.clone(),
            // Changes as disks are mounted.
            kept_out_for(cfg),
        );
        let mut cache = CACHE
            .lock()
            .map_err(|_| AppError::Config("exclusion cache poisoned".into()))?;
        if let Some((cached, engine)) = cache.as_ref()
            && *cached == key
        {
            return Ok(Arc::clone(engine));
        }
        let engine = Arc::new(Self::for_config(cfg)?);
        *cache = Some((key, Arc::clone(&engine)));
        Ok(engine)
    }

    /// fsd's own folders and those macOS keeps it out of, under `dir`:
    /// left out whole, the folder itself too.
    pub fn out_under(&self, dir: &Path) -> Vec<PathBuf> {
        self.own
            .iter()
            .chain(&self.kept_out)
            .filter(|d| d.starts_with(dir))
            .cloned()
            .collect()
    }

    /// Returns true if this path should be excluded from indexing.
    pub fn should_exclude(&self, path: &Path, is_hidden: bool) -> bool {
        self.keeps_out(path) || self.skips(path, is_hidden)
    }

    /// Whether `path` is in a folder macOS keeps fsd out of.
    pub fn keeps_out(&self, path: &Path) -> bool {
        self.kept_out.iter().any(|d| path.starts_with(d))
    }

    /// Whether some of the watch path `root` is kept out, or all of it.
    pub fn keeps_out_of(&self, root: &Path) -> bool {
        self.keeps_out(root) || self.kept_out.iter().any(|d| d.starts_with(root))
    }

    /// The folders kept out under `root`, none inside another.
    pub fn kept_out_in(&self, root: &Path) -> Vec<PathBuf> {
        self.kept_out
            .iter()
            .filter(|d| d.starts_with(root))
            .filter(|d| !self.kept_out.iter().any(|o| o != *d && d.starts_with(o)))
            .cloned()
            .collect()
    }

    /// `should_exclude`, leaving out the folders macOS asks about
    /// (`kept_out`): those are out until fsd is let in, and what it indexed
    /// there before stays meanwhile.
    pub fn skips(&self, path: &Path, is_hidden: bool) -> bool {
        (self.exclude_hidden && is_hidden)
            || self.own.iter().any(|d| path.starts_with(d))
            || self.aliases.iter().any(|d| path.starts_with(d))
            || self.set.is_match(path)
            || self
                .roots
                .iter()
                .any(|(root, set)| path.starts_with(root) && set.is_match(path))
    }

    /// `skips` for a path as the index spells it, a file list's entries
    /// included: a list made on Windows names folders with `\`, which only
    /// Windows takes as a separator, so `**/node_modules/**` would miss
    /// `D:\p\node_modules\x.js` anywhere else.
    pub fn skips_spelled(&self, path: &str, is_hidden: bool) -> bool {
        match windows_spelled(path) {
            Some(slashed) => self.skips(Path::new(&slashed), is_hidden),
            None => self.skips(Path::new(path), is_hidden),
        }
    }
}

/// `path` with `/` for `\` when it is a Windows path (`D:\…`, `\\server\…`)
/// met off Windows. A Unix name may hold a `\`, but a Unix path starts with `/`.
fn windows_spelled(path: &str) -> Option<String> {
    if cfg!(windows) || !path.contains('\\') {
        return None;
    }
    let b = path.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    (drive || path.starts_with("\\\\")).then(|| path.replace('\\', "/"))
}

/// Where macOS's system volume shows the data volume's folders
/// (`/usr/share/firmlinks`): `/Users` is `/System/Volumes/Data/Users`, one
/// folder under two names that `canonicalize` leaves apart. Each is (the
/// name shown, the same folder on the data volume). Empty elsewhere.
pub fn firmlinks() -> &'static [(PathBuf, PathBuf)] {
    static LINKS: OnceLock<Vec<(PathBuf, PathBuf)>> = OnceLock::new();
    LINKS.get_or_init(|| {
        if !cfg!(target_os = "macos") {
            return Vec::new();
        }
        std::fs::read_to_string("/usr/share/firmlinks")
            .map(|t| parse_firmlinks(&t))
            .unwrap_or_default()
    })
}

/// `/usr/share/firmlinks`: a line each, the name shown and, after a tab,
/// the folder's place on the data volume.
fn parse_firmlinks(text: &str) -> Vec<(PathBuf, PathBuf)> {
    let data = Path::new("/System/Volumes/Data");
    text.lines()
        .filter_map(|line| {
            let (shown, on_data) = line.split_once('\t')?;
            let (shown, on_data) = (shown.trim(), on_data.trim().trim_start_matches('/'));
            (shown.starts_with('/') && !on_data.is_empty())
                .then(|| (PathBuf::from(shown), data.join(on_data)))
        })
        .collect()
}

/// `path` by the name macOS shows for it: one under the data volume's
/// name for a firmlinked folder gets the folder's other name, so a watch
/// path given either way is the same one.
pub fn unaliased(path: &Path, links: &[(PathBuf, PathBuf)]) -> PathBuf {
    links
        .iter()
        .find_map(|(shown, on_data)| {
            path.strip_prefix(on_data).ok().map(|rest| {
                if rest.as_os_str().is_empty() {
                    shown.clone()
                } else {
                    shown.join(rest)
                }
            })
        })
        .unwrap_or_else(|| path.to_path_buf())
}

/// The data volume's names of the firmlinked folders some watch path
/// takes in by their other name: a crawl of `/` meets both, so these are
/// left out and each file is indexed once.
pub fn aliases_under(roots: &[PathBuf], links: &[(PathBuf, PathBuf)]) -> Vec<PathBuf> {
    links
        .iter()
        .filter(|(shown, _)| roots.iter().any(|r| shown.starts_with(r)))
        .map(|(_, on_data)| on_data.clone())
        .collect()
}

/// The folders `cfg` leaves out whole wherever they are named by their full
/// path (`/private/var/folders/**`), and macOS's second names (`aliases_under`).
/// Patterns with a wildcard elsewhere have no one place, and aren't here.
pub fn folders_left_out(cfg: &Config) -> Vec<PathBuf> {
    let named = |pattern: &String| -> Option<PathBuf> {
        let folder = pattern.strip_suffix("/**").unwrap_or(pattern);
        let path = Path::new(folder);
        let plain = !folder.contains(['*', '?', '[', ']', '{', '}', '\\'])
            && path.is_absolute()
            && path.parent().is_some()
            && !path.components().any(|c| c.as_os_str() == "..");
        plain.then(|| path.to_path_buf())
    };
    let mut out: Vec<PathBuf> = cfg
        .exclusions
        .path_patterns
        .iter()
        .filter_map(named)
        .collect();
    for w in &cfg.watch {
        out.extend(
            w.exclude
                .iter()
                .filter_map(named)
                .filter(|p| p.starts_with(&w.path)),
        );
    }
    out.extend(aliases_under(&cfg.watch_paths, firmlinks()));
    // The watcher lists the folders above each, which macOS would ask about.
    let kept = kept_out_for(cfg);
    out.retain(|p| !kept.iter().any(|k| p.starts_with(k)));
    out.sort();
    out.dedup();
    out
}

/// The folders under home that macOS asks the user about before a program
/// reads in them: Desktop, Documents and Downloads, other apps' data
/// (containers), files kept in a cloud, and the Photos, Music and TV
/// libraries.
const ASKED_ABOUT: [&str; 11] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Library/Containers",
    "Library/Group Containers",
    "Library/CloudStorage",
    "Library/Mobile Documents",
    "Pictures/Photos Library.photoslibrary",
    "Music/Music",
    "Music/iTunes",
    "Movies/TV",
];

/// On macOS, unless fsd is known to have Full Disk Access: the folders macOS
/// asks about (`ASKED_ABOUT`). Reading in them has macOS ask the user to let fsd in
/// (or refuse it quietly), and ask again whenever fsd is rebuilt, so fsd
/// stays out of them, and the user gives it Full Disk Access in System
/// Settings instead, which Ferry's Settings open. Checked once per start, so
/// fsd is restarted after that, and crawls what it left out.
pub fn kept_out() -> &'static [PathBuf] {
    static DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    DIRS.get_or_init(|| {
        if !cfg!(target_os = "macos") {
            return Vec::new();
        }
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return Vec::new();
        };
        if full_disk_access(&home) == Some(true) {
            return Vec::new();
        }
        resolve_own(&ASKED_ABOUT.map(|d| home.join(d)))
    })
}

/// `kept_out`, and the disks macOS asks about as well: network ones, and those
/// a person plugs in. Not one a watch path is on or in `[disks] allowed`: those
/// were asked for.
fn kept_out_for(cfg: &Config) -> Vec<PathBuf> {
    let mut out = private_folders();
    if !out.is_empty() {
        out.extend(mounts_kept_out(&mounted(), cfg).map(|m| m.path.clone()));
    }
    out
}

/// `kept_out`, and what a test adds. Empty when fsd may read everything.
fn private_folders() -> Vec<PathBuf> {
    #[cfg_attr(not(test), allow(unused_mut))]
    let mut out = kept_out().to_vec();
    #[cfg(test)]
    out.extend(tests::KEPT_OUT.with_borrow(Clone::clone));
    out
}

/// The disk `path` is on, when fsd stays out of it until it is a watch path or
/// in `[disks] allowed`. No disk is asked.
pub fn disk_kept_out(cfg: &Config, path: &Path) -> Option<PathBuf> {
    if private_folders().is_empty() {
        return None;
    }
    mounts_kept_out(&mounted(), cfg)
        .find(|m| m.local && path.starts_with(&m.path))
        .map(|m| m.path.clone())
}

/// A mounted volume, as far as asking about it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mount {
    path: PathBuf,
    /// On this computer, not on a server or waiting for one (`autofs`).
    local: bool,
    /// Shown to the user in the Finder.
    shown: bool,
}

fn mounts_kept_out<'a>(mounts: &'a [Mount], cfg: &'a Config) -> impl Iterator<Item = &'a Mount> {
    mounts
        .iter()
        .filter(|m| m.path.parent().is_some())
        .filter(|m| !m.local || (m.shown && m.path.starts_with("/Volumes")))
        .filter(|m| !cfg.watch_paths.iter().any(|r| r.starts_with(&m.path)))
        .filter(|m| !m.local || !cfg.disks.allowed.contains(&m.path))
}

/// `mounts`, or what a test says is mounted.
fn mounted() -> Vec<Mount> {
    #[cfg(test)]
    if let Some(m) = tests::MOUNTS.with_borrow(Clone::clone) {
        return m;
    }
    mounts()
}

/// The volumes mounted now, from what the kernel holds: no volume is asked,
/// so a server that is gone delays nothing.
#[cfg(target_os = "macos")]
fn mounts() -> Vec<Mount> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: a null buffer asks for the count alone.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    let Ok(count) = usize::try_from(count) else {
        return Vec::new();
    };
    // Room for some mounted between the two calls.
    let room = count + 8;
    let mut list: Vec<libc::statfs> = Vec::with_capacity(room);
    let Ok(bytes) = libc::c_int::try_from(room * std::mem::size_of::<libc::statfs>()) else {
        return Vec::new();
    };
    // SAFETY: the buffer holds `bytes` bytes, and the kernel fills as many
    // whole structs as it returns, never more than fit.
    unsafe {
        let filled = libc::getfsstat(list.as_mut_ptr(), bytes, libc::MNT_NOWAIT);
        list.set_len(usize::try_from(filled).unwrap_or(0).min(room));
    }
    let mut out: Vec<Mount> = list
        .iter()
        .map(|s| {
            // SAFETY: the kernel ends the mount point's name with a NUL.
            let at = unsafe { std::ffi::CStr::from_ptr(s.f_mntonname.as_ptr()) };
            let has = |flag: libc::c_int| s.f_flags & flag as u32 != 0;
            Mount {
                path: PathBuf::from(std::ffi::OsStr::from_bytes(at.to_bytes())),
                local: has(libc::MNT_LOCAL),
                shown: !has(libc::MNT_DONTBROWSE),
            }
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[cfg(not(target_os = "macos"))]
fn mounts() -> Vec<Mount> {
    Vec::new()
}

/// Where volumes are mounted now, on macOS.
#[cfg(not(target_os = "linux"))]
pub(crate) fn mount_points() -> Vec<PathBuf> {
    mounts().into_iter().map(|m| m.path).collect()
}

/// Whether fsd may read a TCC database, which only a program with Full Disk
/// Access may: refused, macOS shows no prompt, so this tells without asking.
/// The user's, then the computer's: macOS 27 may have no database for the
/// user. None when neither tells.
fn full_disk_access(home: &Path) -> Option<bool> {
    let db = "Library/Application Support/com.apple.TCC/TCC.db";
    may_read(&home.join(db)).or_else(|| may_read(&Path::new("/").join(db)))
}

/// Whether `file` can be read; None when that fails for another reason than
/// being refused.
fn may_read(file: &Path) -> Option<bool> {
    match std::fs::File::open(file) {
        Ok(_) => Some(true),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Some(false),
        Err(_) => None,
    }
}

/// `full_disk_access` for the user fsd runs as, asked anew each time:
/// `kept_out` keeps what was true at the start.
pub fn has_full_disk_access() -> Option<bool> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    full_disk_access(&PathBuf::from(std::env::var_os("HOME")?))
}

/// The folders of `kept_out` that are there and that `cfg` would index, and
/// the disks left out that a person would know.
pub fn kept_out_under(cfg: &Config) -> Vec<PathBuf> {
    let mut out = under_watch_paths(kept_out(), cfg);
    if !kept_out().is_empty() {
        let mounts = mounts();
        out.extend(
            mounts_kept_out(&mounts, cfg)
                .filter(|m| m.shown && cfg.watch_paths.iter().any(|r| m.path.starts_with(r)))
                .map(|m| m.path.clone()),
        );
    }
    out
}

fn under_watch_paths(dirs: &[PathBuf], cfg: &Config) -> Vec<PathBuf> {
    dirs.iter()
        .filter(|d| {
            cfg.watch_paths
                .iter()
                .any(|r| d.starts_with(r) || r.starts_with(d))
        })
        .filter(|d| d.exists())
        .cloned()
        .collect()
}

/// Logs each of fsd's own folders that lies under a watch path, once per
/// start: it is left out of the index. So is each folder macOS keeps fsd
/// out of (`kept_out`).
pub fn log_own_dirs_under(cfg: &Config) {
    for dir in kept_out_under(cfg) {
        tracing::warn!(
            "fsd has no Full Disk Access, so {} is not indexed: give it \
             Full Disk Access in System Settings > Privacy & Security, \
             then restart it (an external disk alone: `fs watch add`)",
            dir.display()
        );
    }
    for dir in resolve_own(&own_dirs(cfg)) {
        if let Some(root) = cfg.watch_paths.iter().find(|r| dir.starts_with(r)) {
            tracing::info!(
                "{} is under watch path {}; it is not indexed",
                dir.display(),
                root.display()
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Network mount detection - platform-specific
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
pub fn is_network_mount(path: &Path) -> bool {
    let Ok(mounts) = std::fs::read_to_string("/proc/mounts") else {
        return false;
    };
    network_by_mount_table(&mounts, path)
}

/// The deepest mount point holding `path` decides, so a local disk mounted
/// inside a network share is local.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn network_by_mount_table(mounts: &str, path: &Path) -> bool {
    mounts
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let _device = parts.next()?;
            // /proc/mounts escapes the space in a mount point as \040.
            let point = parts.next()?.replace("\\040", " ");
            let fstype = parts.next()?;
            path.starts_with(&point)
                .then(|| (point.len(), fstype.to_owned()))
        })
        .max_by_key(|(len, _)| *len)
        .is_some_and(|(_, fstype)| {
            matches!(
                fstype.as_str(),
                "nfs" | "nfs4" | "cifs" | "smbfs" | "smb3" | "fuse.sshfs"
            )
        })
}

#[cfg(target_os = "macos")]
pub fn is_network_mount(path: &Path) -> bool {
    use nix::sys::statfs::statfs;
    statfs(path)
        .map(|st| {
            matches!(
                st.filesystem_type_name(),
                "nfs" | "smbfs" | "afpfs" | "webdav"
            )
        })
        .unwrap_or(false)
}

#[cfg(windows)]
pub fn is_network_mount(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOTE_VAL: u32 = 4;
    let root: Vec<u16> = path
        .components()
        .next()
        .map(|c| {
            let mut v: Vec<u16> = c.as_os_str().encode_wide().collect();
            if !v.ends_with(&[b'\\' as u16]) {
                v.push(b'\\' as u16);
            }
            v.push(0);
            v
        })
        .unwrap_or_else(|| vec![0]);
    let drive_type = unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) };
    drive_type == DRIVE_REMOTE_VAL
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn is_network_mount(_path: &Path) -> bool {
    false
}

// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) mod tests {
    thread_local! {
        /// Kept out besides, for engines this thread makes.
        pub static KEPT_OUT: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
        /// What is mounted, for this thread.
        pub(super) static MOUNTS: std::cell::RefCell<Option<Vec<Mount>>> = const { std::cell::RefCell::new(None) };
    }

    /// As without Full Disk Access, with an external disk at each of `disks`.
    #[cfg(target_os = "macos")]
    pub fn disks_plugged_in(disks: &[&Path]) {
        KEPT_OUT.with_borrow_mut(|k| k.push(PathBuf::from("/private folder")));
        MOUNTS.set(Some(
            disks
                .iter()
                .map(|d| Mount {
                    path: d.to_path_buf(),
                    local: true,
                    shown: true,
                })
                .collect(),
        ));
    }

    #[test]
    fn a_skip_list_lets_in_only_what_it_drops() {
        let list = |patterns: &[&str], hidden: bool| SkipList {
            patterns: patterns.iter().map(|p| p.to_string()).collect(),
            hidden,
            roots: vec![],
        };
        let a = list(&["**/cache"], true);
        assert!(!a.lets_in(&a));
        assert!(!a.lets_in(&list(&["**/cache", "**/tmp"], true)));
        assert!(a.lets_in(&list(&[], true)));
        assert!(a.lets_in(&list(&["**/cache"], false)));
        assert!(!list(&[], false).lets_in(&a));
        let mut rooted = a.clone();
        rooted.roots = vec![(PathBuf::from("/w"), vec!["**/x".into()])];
        assert!(rooted.lets_in(&a));
        assert!(!a.lets_in(&rooted));
    }

    use super::*;
    use crate::config::ExclusionConfig;

    const FIRMLINKS: &str =
        "/AppleInternal\tAppleInternal\n/Users\tUsers\n/usr/local\tusr/local\n\nbad line\n";

    #[cfg(unix)]
    #[test]
    fn folders_left_out_whole_are_the_ones_named_by_their_path() {
        let patterns = [
            "/w/tmp/**",
            "/w/bare",
            "**/target/**",
            "/w/*/x/**",
            "/w/a/../b/**",
            "/**",
            "rel/**",
            "/w/{a,b}/**",
        ];
        let mut cfg = config(&patterns, "/data");
        cfg.watch_paths = vec![PathBuf::from("/w")];
        cfg.watch.push(crate::config::RootConfig {
            path: PathBuf::from("/w"),
            mode: Default::default(),
            poll_secs: 900,
            content: true,
            exclude: vec!["/w/own/**".into(), "/elsewhere/**".into()],
        });
        assert_eq!(
            folders_left_out(&cfg),
            ["/w/bare", "/w/own", "/w/tmp"].map(PathBuf::from)
        );
    }

    #[test]
    fn a_firmlinked_folder_is_one_folder_by_either_name() {
        let links = parse_firmlinks(FIRMLINKS);
        assert_eq!(
            links[1],
            (
                PathBuf::from("/Users"),
                PathBuf::from("/System/Volumes/Data/Users")
            )
        );
        assert_eq!(links.len(), 3);
        let p = |s: &str| unaliased(Path::new(s), &links);
        assert_eq!(
            p("/System/Volumes/Data/Users/me/projects"),
            Path::new("/Users/me/projects")
        );
        assert_eq!(p("/System/Volumes/Data/Users"), Path::new("/Users"));
        assert_eq!(
            p("/System/Volumes/Data/usr/local/bin"),
            Path::new("/usr/local/bin")
        );
        assert_eq!(p("/Users/me"), Path::new("/Users/me"));
        assert_eq!(
            p("/System/Volumes/Data/other"),
            Path::new("/System/Volumes/Data/other")
        );
    }

    #[test]
    fn a_crawl_of_the_top_skips_the_data_volumes_second_names() {
        let links = parse_firmlinks(FIRMLINKS);
        let out = aliases_under(&[PathBuf::from("/")], &links);
        assert_eq!(out.len(), 3);
        let mut engine = make_engine(&[], false);
        engine.aliases = out;
        assert!(engine.should_exclude(Path::new("/System/Volumes/Data/Users/me/a.txt"), false));
        assert!(!engine.should_exclude(Path::new("/Users/me/a.txt"), false));
        assert!(!engine.should_exclude(Path::new("/System/Volumes/Data/other/a.txt"), false));
        // Watching only home, the data volume's names aren't met; watching the data volume
        // itself, they're its only names.
        let home = [PathBuf::from("/Users/me")];
        assert!(aliases_under(&home, &links).is_empty());
        let data = [PathBuf::from("/System/Volumes/Data")];
        assert!(aliases_under(&data, &links).is_empty());
        let users = [PathBuf::from("/Users")];
        assert_eq!(
            aliases_under(&users, &links),
            [PathBuf::from("/System/Volumes/Data/Users")]
        );
    }

    fn make_engine(patterns: &[&str], exclude_hidden: bool) -> ExclusionEngine {
        ExclusionEngine::new(&ExclusionConfig {
            path_patterns: patterns.iter().map(|s| s.to_string()).collect(),
            exclude_hidden,
            max_content_size_bytes: 0,
            skip_network_content: false,
        })
        .unwrap()
    }

    #[test]
    fn mount_table_uses_the_deepest_mount_point() {
        let table = "/dev/sda1 / ext4 rw 0 0\n\
                     server:/share /mnt/nfs nfs4 rw 0 0\n\
                     /dev/sdb1 /mnt/nfs/local ext4 rw 0 0\n\
                     //host/my\\040share /mnt/my\\040share cifs rw 0 0\n";
        assert!(network_by_mount_table(table, Path::new("/mnt/nfs/a")));
        assert!(!network_by_mount_table(table, Path::new("/mnt/nfsdata/a")));
        assert!(!network_by_mount_table(
            table,
            Path::new("/mnt/nfs/local/a")
        ));
        assert!(network_by_mount_table(table, Path::new("/mnt/my share/a")));
        assert!(!network_by_mount_table(table, Path::new("/home/a")));
    }

    #[test]
    fn star_crosses_separators_as_the_glob_crate_did() {
        let eng = make_engine(&["/w/*.pyc", "**/target/**"], false);
        assert!(eng.should_exclude(Path::new("/w/a/b/c.pyc"), false));
        assert!(eng.should_exclude(Path::new("/p/target/debug/x"), false));
        assert!(!eng.should_exclude(Path::new("/p/target"), false));
        assert!(!eng.should_exclude(Path::new("/p/targets/x"), false));
    }

    #[test]
    fn folders_kept_out_are_left_out_with_all_under_them() {
        let mut eng = make_engine(&[], false);
        eng.kept_out = vec![PathBuf::from("/Users/me/Documents")];
        assert!(eng.should_exclude(Path::new("/Users/me/Documents"), false));
        assert!(eng.should_exclude(Path::new("/Users/me/Documents/a/b.txt"), false));
        assert!(!eng.should_exclude(Path::new("/Users/me/Documents2/b.txt"), false));
        assert!(!eng.should_exclude(Path::new("/Users/me/projects"), false));
    }

    #[test]
    fn only_the_outermost_folders_kept_out_are_told_for_a_root() {
        let mut eng = make_engine(&[], false);
        let p = |s: &str| PathBuf::from(s);
        eng.kept_out = vec![p("/U/me/Documents"), p("/U/me/Documents/nas"), p("/V/usb")];
        assert_eq!(eng.kept_out_in(Path::new("/U")), [p("/U/me/Documents")]);
        assert!(eng.keeps_out_of(Path::new("/U")));
        assert!(eng.keeps_out_of(Path::new("/U/me/Documents/a")));
        assert!(!eng.keeps_out_of(Path::new("/U/me/projects")));
    }

    #[test]
    fn disks_macos_asks_about_are_kept_out_unless_watched() {
        let m = |path: &str, local, shown| Mount {
            path: PathBuf::from(path),
            local,
            shown,
        };
        let mounts = [
            m("/", true, true),
            m("/System/Volumes/Data", true, false),
            m("/System/Volumes/Data/home", false, false),
            m("/Users/me/share", false, true),
            m("/Volumes/Recovery", true, false),
            m("/Volumes/USB", true, true),
        ];
        let out = |roots: &[&str], allowed: &[&str]| -> Vec<String> {
            let text = "watch_paths = []\ndata_dir = 'd'\nlog_dir = 'l'\n";
            let mut cfg = crate::config::from_text(text, Path::new("c.toml")).unwrap();
            cfg.watch_paths = roots.iter().map(PathBuf::from).collect();
            cfg.disks.allowed = allowed.iter().map(PathBuf::from).collect();
            mounts_kept_out(&mounts, &cfg)
                .map(|m| m.path.display().to_string())
                .collect()
        };
        let auto = "/System/Volumes/Data/home";
        let share = "/Users/me/share";
        assert_eq!(out(&["/"], &[]), [auto, share, "/Volumes/USB"]);
        assert_eq!(out(&["/", "/Volumes/USB/x"], &[]), [auto, share]);
        assert_eq!(out(&["/"], &["/Volumes/USB", share]), [auto, share]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_startup_disk_is_among_the_mounts() {
        let found = mounts();
        assert!(found.iter().any(|m| m.path == Path::new("/") && m.local));
    }

    #[test]
    fn full_disk_access_counts_only_a_refusal_as_none() {
        let home = tempfile::TempDir::new().unwrap();
        let db = home.path().join("TCC.db");
        assert_eq!(may_read(&db), None, "no database tells nothing");
        std::fs::write(&db, "").unwrap();
        assert_eq!(may_read(&db), Some(true));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o000)).unwrap();
            // Root reads it whatever its mode says.
            if std::fs::File::open(&db).is_err() {
                assert_eq!(may_read(&db), Some(false));
            }
        }
    }

    #[test]
    fn folders_kept_out_are_told_only_where_they_would_be_indexed() {
        let home = tempfile::TempDir::new().unwrap();
        let docs = home.path().join("Documents");
        std::fs::create_dir_all(docs.join("a")).unwrap();
        let dirs = [docs.clone(), home.path().join("Downloads")];
        let mut cfg = config(&[], "/d");
        let mut told = |root: &Path| {
            cfg.watch_paths = vec![root.to_path_buf()];
            under_watch_paths(&dirs, &cfg)
        };
        assert_eq!(
            told(home.path()),
            std::slice::from_ref(&docs),
            "Downloads isn't there"
        );
        assert_eq!(told(&docs.join("a")), std::slice::from_ref(&docs));
        assert!(told(&home.path().join("projects")).is_empty());
    }

    fn config(patterns: &[&str], data_dir: &str) -> Config {
        let mut cfg: Config = toml::from_str(&format!(
            "data_dir = '{data_dir}'
log_dir = '{data_dir}/logs'"
        ))
        .unwrap();
        cfg.exclusions.path_patterns = patterns.iter().map(|s| s.to_string()).collect();
        cfg
    }

    #[test]
    fn a_windows_path_matches_off_windows_too() {
        let eng = ExclusionEngine::new(&ExclusionConfig {
            path_patterns: vec!["**/node_modules/**".into()],
            ..ExclusionConfig::default()
        })
        .unwrap();
        assert!(eng.skips_spelled(r"D:\p\node_modules\x.js", false));
        assert!(eng.skips_spelled(r"\\nas\share\node_modules\x.js", false));
        assert!(eng.skips_spelled("/p/node_modules/x.js", false));
        assert!(!eng.skips_spelled(r"D:\p\main.rs", false));
        // A Unix name with a backslash in it stays one name.
        assert!(!eng.skips_spelled(r"/p/a\node_modules\b", false));
    }

    #[test]
    fn shared_engine_follows_pattern_changes() {
        let a = config(&["**/a/**"], "/d");
        let b = config(&["**/b/**"], "/d");
        assert!(
            ExclusionEngine::shared(&a)
                .unwrap()
                .should_exclude(Path::new("/x/a/f"), false)
        );
        let eng = ExclusionEngine::shared(&b).unwrap();
        assert!(!eng.should_exclude(Path::new("/x/a/f"), false));
        assert!(eng.should_exclude(Path::new("/x/b/f"), false));
    }

    #[test]
    fn a_watch_paths_own_patterns_apply_only_under_it() {
        let mut cfg = config(&[], "/d");
        cfg.watch.push(crate::config::RootConfig {
            path: PathBuf::from("/nas"),
            mode: Default::default(),
            poll_secs: 900,
            content: true,
            exclude: vec!["**/@eaDir/**".into()],
        });
        let eng = ExclusionEngine::shared(&cfg).unwrap();
        assert!(eng.should_exclude(Path::new("/nas/photos/@eaDir/thumb.jpg"), false));
        assert!(!eng.should_exclude(Path::new("/home/@eaDir/thumb.jpg"), false));
        assert!(!eng.should_exclude(Path::new("/nas/photos/a.jpg"), false));
    }

    #[test]
    fn the_daemons_own_folders_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = resolve_own(&[dir.path().to_path_buf()]).remove(0);
        std::fs::create_dir_all(root.join("data").join("logs")).unwrap();
        let cfg = config(&[], &root.join("data").to_string_lossy());
        let eng = ExclusionEngine::for_config(&cfg).unwrap();
        assert!(eng.should_exclude(&root.join("data"), false));
        assert!(eng.should_exclude(&root.join("data").join("index.fsid"), false));
        assert!(eng.should_exclude(&root.join("data").join("logs").join("x.log"), false));
        assert!(!eng.should_exclude(&root.join("database.txt"), false));
        assert!(!eng.should_exclude(&root.join("src").join("data"), false));
        // The pattern-only engine leaves them in.
        assert!(
            !ExclusionEngine::new(&cfg.exclusions)
                .unwrap()
                .should_exclude(&root.join("data").join("index.fsid"), false)
        );
    }

    #[test]
    fn glob_node_modules_excluded() {
        let eng = make_engine(&["**/node_modules/**"], false);
        assert!(eng.should_exclude(Path::new("/project/node_modules/lodash/index.js"), false));
    }

    #[test]
    fn non_matching_path_not_excluded() {
        let eng = make_engine(&["**/node_modules/**"], false);
        assert!(!eng.should_exclude(Path::new("/project/src/main.rs"), false));
    }

    #[test]
    fn hidden_excluded_when_flag_set() {
        let eng = make_engine(&[], true);
        assert!(eng.should_exclude(Path::new("/home/user/.bashrc"), true));
    }

    #[test]
    fn hidden_not_excluded_when_flag_unset() {
        let eng = make_engine(&[], false);
        assert!(!eng.should_exclude(Path::new("/home/user/.bashrc"), true));
    }
}
