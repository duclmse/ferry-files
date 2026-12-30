use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::config::{Config, ContentConfig};
use crate::disks_kept::mount_points;

use super::archive::resolve_limit;
use super::exclusions::is_network_mount;

/// Which files' content is read: with the limits of `[content]`, capped by
/// `max_content_size_bytes`, except under a folder whose `[[watch]]` table turns
/// content off, and on a network mount when `skip_network_content` is set.
/// The crawl, the watcher and archive indexing all ask here, path by path, as a
/// folder inside a watch path may differ from it.
pub struct ContentRules {
    limits: ContentConfig,
    /// Each `[[watch]]` table's folder and whether it takes content.
    tables: Vec<(PathBuf, bool)>,
    /// The folder asked about and the mounts inside it: whether each is a
    /// network share.
    mounts: Vec<(PathBuf, bool)>,
}

impl ContentRules {
    /// For the files at and under `under`.
    pub fn new(cfg: &Config, under: &Path) -> Self {
        Self::with_mounts(cfg, under, mount_points, is_network_mount)
    }

    fn with_mounts(
        cfg: &Config,
        under: &Path,
        points: impl FnOnce() -> Vec<PathBuf>,
        is_network: impl Fn(&Path) -> bool,
    ) -> Self {
        let mounts = if cfg.exclusions.skip_network_content {
            std::iter::once(under.to_path_buf())
                .chain(
                    points()
                        .into_iter()
                        .filter(|p| p != under && p.starts_with(under)),
                )
                .map(|p| {
                    let network = is_network(&p);
                    (p, network)
                })
                .collect()
        } else {
            Vec::new()
        };
        Self {
            limits: cfg.content.capped(cfg.exclusions.max_content_size_bytes),
            tables: cfg
                .watch
                .iter()
                .map(|t| (t.path.clone(), t.content))
                .collect(),
            mounts,
        }
    }

    /// The limits for `path`; none where no content is read.
    pub fn at(&self, path: &Path) -> Option<&ContentConfig> {
        fn deepest(list: &[(PathBuf, bool)], path: &Path) -> Option<bool> {
            list.iter()
                .filter(|(at, _)| path.starts_with(at))
                .max_by_key(|(at, _)| at.as_os_str().len())
                .map(|(_, v)| *v)
        }
        let on = deepest(&self.tables, path).unwrap_or(true)
            && !deepest(&self.mounts, path).unwrap_or(false);
        on.then_some(&self.limits)
    }

    /// Whether the folder asked about is itself on a network share that is skipped.
    pub fn on_network(&self) -> bool {
        self.mounts.first().is_some_and(|(_, network)| *network)
    }
}

/// Which paths' text the index keeps, as the settings are now: what
/// [`ContentRules`] reads, asked for any path at any time.
pub struct ContentSettings {
    roots: Vec<(PathBuf, ContentRules)>,
    /// For what is under no watch path any more.
    elsewhere: ContentRules,
    /// `[archive_index] inner_extension_limits`.
    inner: HashMap<String, u64>,
}

impl ContentSettings {
    pub fn new(cfg: &Config) -> Self {
        Self {
            roots: cfg
                .watch_paths
                .iter()
                .map(|r| (r.clone(), ContentRules::new(cfg, r)))
                .collect(),
            elsewhere: ContentRules::new(cfg, Path::new("")),
            inner: cfg.archive_index.inner_extension_limits.clone(),
        }
    }

    /// Whether `path`, a file or an archive's entry, has its content read.
    pub fn wants(&self, path: &str) -> bool {
        let file = Path::new(path);
        let rules = self
            .roots
            .iter()
            .filter(|(root, _)| file.starts_with(root))
            .max_by_key(|(root, _)| root.as_os_str().len())
            .map_or(&self.elsewhere, |(_, rules)| rules);
        let Some(limits) = rules.at(file) else {
            return false;
        };
        if path.contains("!/") {
            let ext = file.extension().and_then(|e| e.to_str());
            let ext = ext.map(str::to_lowercase);
            resolve_limit(&ext, &self.inner, &limits.extension_limits) > 0
        } else {
            content_limit(file, limits).is_some()
        }
    }
}

/// The settings that decide which files have their content read, as text that
/// is the same while they are. How much of a file is read is not among them.
pub fn content_signature(cfg: &Config) -> String {
    let read = |limits: &HashMap<String, u64>| -> BTreeMap<String, bool> {
        limits.iter().map(|(e, v)| (e.clone(), *v > 0)).collect()
    };
    let limits = cfg.content.capped(cfg.exclusions.max_content_size_bytes);
    // The folders that differ from what is around them.
    let mut folders: Vec<(&Path, bool)> = cfg
        .watch
        .iter()
        .filter(|t| {
            let around = cfg
                .watch
                .iter()
                .filter(|o| o.path != t.path && t.path.starts_with(&o.path))
                .max_by_key(|o| o.path.as_os_str().len());
            t.content != around.is_none_or(|o| o.content)
        })
        .map(|t| (t.path.as_path(), t.content))
        .collect();
    folders.sort();
    format!(
        "{:?}",
        (
            cfg.exclusions.skip_network_content,
            read(&limits.extension_limits),
            read(&cfg.archive_index.inner_extension_limits),
            folders,
        )
    )
}

/// Returns the maximum bytes to index for this file's extension.
/// `None` means skip content indexing entirely.
pub fn content_limit(path: &Path, cfg: &ContentConfig) -> Option<u64> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase());

    if let Some(ref ext) = ext
        && let Some(&limit) = cfg.extension_limits.get(ext.as_str())
    {
        return if limit == 0 { None } else { Some(limit) };
    }
    if let Some(&limit) = cfg.extension_limits.get("*") {
        return if limit == 0 { None } else { Some(limit) };
    }
    None
}

/// Binary detection: scan first 8 KB. If > 0.1% of bytes are NUL → binary.
pub fn is_binary(buf: &[u8]) -> bool {
    let scan = if buf.len() > 8192 { &buf[..8192] } else { buf };
    if scan.is_empty() {
        return false;
    }
    let null_count = scan.iter().filter(|&&b| b == 0).count();
    null_count * 1000 > scan.len()
}

/// Extract indexable text from raw bytes (used by archive crawler).
/// Returns `None` if binary detected.
pub fn extract_content_from_bytes(buf: &[u8]) -> Option<String> {
    if is_binary(buf) {
        return None;
    }
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(buf) {
        let (cow, _, _) = enc.decode(&buf[bom_len..]);
        return Some(cow.into_owned());
    }
    let (cow, _, _) = encoding_rs::UTF_8.decode(buf);
    Some(cow.into_owned())
}

/// The first `max_bytes` of a file as text, reading no more than that.
/// `None` for a binary or unreadable file. Blocking: for crawl threads.
pub fn read_content(path: &Path, max_bytes: u64) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len().min(max_bytes);
    let mut buf = Vec::with_capacity(len as usize);
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    extract_content_from_bytes(&buf)
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_content_signature_changes_with_what_is_read_only() {
        let cfg = |extra: &str| {
            let text = format!("watch_paths = ['/w']\ndata_dir = '/d'\nlog_dir = '/l'\n{extra}");
            content_signature(&crate::config::from_text(&text, Path::new("/c.toml")).unwrap())
        };
        let txt = |n: u32| format!("[content]\nextension_limits = {{ txt = {n} }}\n");
        assert_eq!(cfg(&txt(10)), cfg(&txt(20)));
        assert_ne!(cfg(&txt(10)), cfg(&txt(0)));
        let table = |path: &str, on: bool| format!("[[watch]]\npath = '{path}'\ncontent = {on}\n");
        assert_eq!(cfg(""), cfg(&table("/w/a", true)));
        assert_ne!(cfg(""), cfg(&table("/w/a", false)));
        let off = table("/w/a", false);
        assert_ne!(cfg(&off), cfg(&(off.clone() + &table("/w/a/b", true))));
        assert_eq!(cfg(&off), cfg(&(off.clone() + &table("/w/a/b", false))));
    }
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn cfg(map: &[(&str, u64)]) -> ContentConfig {
        ContentConfig {
            extension_limits: map.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        }
    }

    #[test]
    fn read_content_stops_at_the_limit() {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(&b"x".repeat(3 * 1024 * 1024)).unwrap();
        let text = read_content(f.path(), 10).unwrap();
        assert_eq!(text, "x".repeat(10));
        assert!(read_content(Path::new("/no/such/file"), 10).is_none());
    }

    #[test]
    fn cap_lowers_limits_but_keeps_zero_as_skip() {
        let capped = cfg(&[("rs", 524_288), ("md", 1000), ("bin", 0)]).capped(4096);
        assert_eq!(content_limit(Path::new("a.rs"), &capped), Some(4096));
        assert_eq!(content_limit(Path::new("a.md"), &capped), Some(1000));
        assert_eq!(content_limit(Path::new("a.bin"), &capped), None);
        let uncapped = cfg(&[("rs", 524_288)]).capped(0);
        assert_eq!(content_limit(Path::new("a.rs"), &uncapped), Some(524_288));
    }

    fn config() -> Config {
        let here = tempfile::tempdir().unwrap();
        // A TOML literal string, so Windows' backslashes stay.
        let dir = here.path().display();
        let text = format!("watch_paths = ['{dir}']\ndata_dir = '{dir}'\nlog_dir = '{dir}'");
        crate::config::from_text(&text, &here.path().join("config.toml")).unwrap()
    }

    #[test]
    fn content_rules_apply_the_global_cap() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = config();
        c.content = cfg(&[("rs", 524_288)]);
        c.exclusions.max_content_size_bytes = 100;
        let rules = ContentRules::new(&c, dir.path());
        let limits = rules.at(&dir.path().join("a.rs")).unwrap();
        assert_eq!(content_limit(Path::new("a.rs"), limits), Some(100));
    }

    #[test]
    fn a_network_share_inside_a_folder_is_skipped() {
        let mut c = config();
        c.exclusions.skip_network_content = true;
        let rules = ContentRules::with_mounts(
            &c,
            Path::new("/home"),
            || {
                vec![
                    "/home/share".into(),
                    "/home/share/usb".into(),
                    "/other".into(),
                ]
            },
            |p| p == Path::new("/home/share"),
        );
        assert!(rules.at(Path::new("/home/a.txt")).is_some());
        assert!(rules.at(Path::new("/home/share/a.txt")).is_none());
        // A local disk mounted inside the share is local.
        assert!(rules.at(Path::new("/home/share/usb/a.txt")).is_some());
    }

    #[test]
    fn utf8_text_extracted() {
        assert_eq!(
            extract_content_from_bytes(b"hello world"),
            Some("hello world".to_string())
        );
    }

    #[test]
    fn png_binary_header_returns_none() {
        let mut bin = vec![0u8; 100];
        bin[0] = 0x89;
        assert!(is_binary(&bin));
        assert_eq!(extract_content_from_bytes(&bin), None);
    }

    #[test]
    fn content_limit_extension_match() {
        let c = cfg(&[("rs", 1024), ("*", 0)]);
        assert_eq!(content_limit(Path::new("foo.rs"), &c), Some(1024));
    }

    #[test]
    fn content_limit_wildcard_fallback() {
        let c = cfg(&[("*", 512)]);
        assert_eq!(content_limit(Path::new("foo.txt"), &c), Some(512));
    }

    #[test]
    fn content_limit_zero_means_none() {
        let c = cfg(&[("rs", 0)]);
        assert_eq!(content_limit(Path::new("foo.rs"), &c), None);
    }

    #[test]
    fn content_limit_no_match_returns_none() {
        let c = cfg(&[("rs", 1024)]);
        assert_eq!(content_limit(Path::new("foo.txt"), &c), None);
    }

    #[test]
    fn small_text_file_extracted() {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(b"fn main() {}").unwrap();
        assert_eq!(read_content(f.path(), 4096), Some("fn main() {}".into()));
    }

    #[test]
    fn file_truncated_to_max_bytes() {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(b"abcdefghij").unwrap();
        assert_eq!(read_content(f.path(), 5), Some("abcde".into()));
    }
}
