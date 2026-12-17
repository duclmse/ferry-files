//! What a shared daemon shows each user.
//!
//! A daemon run as a system service indexes every user's home folder, and
//! its index would show each user the names in the others'. For a user who
//! isn't an administrator, results inside another user's home folder (and
//! the system administrator's) are left out of searches and change notices.
//! Administrators and the daemon's own account see everything.
//!
//! This hides names; it doesn't check permissions. A file another user
//! shared by its permissions stays hidden, and a file outside the home
//! folders shows to everyone, as before.

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

use crate::query::glob::like_escape;
use crate::store::Condition;

/// Folders whose contents are hidden, each but for some folders inside it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Hidden {
    rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    dir: String,
    keep: Vec<String>,
}

impl Hidden {
    /// Hides nothing: an administrator, the daemon's own account, or a
    /// daemon that serves only its own user.
    pub fn none() -> Self {
        Self::default()
    }

    /// For a user whose home folder is `home` (`None`: unknown, so every
    /// home folder is hidden).
    pub fn for_home(home: Option<&Path>) -> Self {
        let homes = homes();
        let homes: Vec<(&str, &[&str])> = homes.iter().map(|(d, k)| (d.as_str(), *k)).collect();
        Self::new(&homes, home.and_then(Path::to_str))
    }

    /// `homes` are the folders holding users' home folders, each with the
    /// shared folders in it that every user may see; `own` is the user's.
    fn new(homes: &[(&str, &[&str])], own: Option<&str>) -> Self {
        let own = own.map(|o| o.trim_end_matches(['/', '\\']));
        let rules = homes
            .iter()
            .map(|&(dir, shared)| {
                let dir = dir.trim_end_matches(['/', '\\']).to_owned();
                let mut keep: Vec<String> = shared
                    .iter()
                    .map(|s| format!("{dir}{}{s}", separator(&dir)))
                    .collect();
                keep.extend(own.filter(|o| under(o, &dir)).map(str::to_owned));
                Rule { dir, keep }
            })
            .collect();
        Self { rules }
    }

    pub fn is_none(&self) -> bool {
        self.rules.is_empty()
    }

    /// Whether `path` may be shown.
    pub fn shows(&self, path: &str) -> bool {
        self.rules
            .iter()
            .all(|r| !under(path, &r.dir) || r.keep.iter().any(|k| same(path, k) || under(path, k)))
    }

    /// Whether everything under `path`, and `path` itself, may be shown:
    /// totals over a folder holding a hidden one would tell what it holds.
    pub fn shows_all_under(&self, path: &str) -> bool {
        let path = path.trim_end_matches(['/', '\\']);
        self.shows(path)
            && self.rules.iter().all(|r| {
                r.keep.iter().any(|k| same(path, k) || under(path, k)) || !holds(path, &r.dir)
            })
    }

    /// The same rule as [`Hidden::shows`] in SQL, added to a query's
    /// conditions so that the store leaves the rows out and pages stay
    /// whole.
    pub fn conditions(&self) -> Vec<Condition> {
        self.rules
            .iter()
            .map(|r| {
                let mut hide = vec![Condition::ParentPath(r.dir.clone())];
                if !r.keep.is_empty() {
                    let kept = r
                        .keep
                        .iter()
                        .flat_map(|k| {
                            [
                                vec![Condition::ParentPath(k.clone())],
                                vec![Condition::PathLike(like_escape(k))],
                            ]
                        })
                        .collect();
                    hide.push(Condition::Not(vec![Condition::Or(kept)]));
                }
                Condition::Not(hide)
            })
            .collect()
    }
}

/// A change notice as `hidden` lets it be seen: an `Applied` keeps only
/// the folders shown, and is dropped when none are, as it would only say
/// that something changed in another user's home. Its count stays the
/// whole batch's.
///
/// A notice that names the most folders it can may have left out some
/// that are shown; it goes on with none named, so the client refreshes
/// what it shows.
pub fn notice_for(
    notice: fs_protocol::ipc_protocol::Notice,
    hidden: &Hidden,
) -> Option<fs_protocol::ipc_protocol::Notice> {
    use fs_protocol::ipc_protocol::{Notice, NOTICE_FOLDERS};
    match notice {
        Notice::Applied { events, folders } if !hidden.is_none() => {
            let full = folders.len() >= NOTICE_FOLDERS;
            let shown: Vec<String> = folders.into_iter().filter(|f| hidden.shows(f)).collect();
            (full || !shown.is_empty()).then_some(Notice::Applied {
                events,
                folders: shown,
            })
        }
        other => Some(other),
    }
}

fn separator(dir: &str) -> char {
    if dir.contains('\\') {
        '\\'
    } else {
        '/'
    }
}

/// ASCII case is ignored, as the store's `LIKE` does, so both agree.
fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `path` is inside `dir`.
fn under(path: &str, dir: &str) -> bool {
    path.len() > dir.len()
        && path.is_char_boundary(dir.len())
        && same(&path[..dir.len()], dir)
        && matches!(path.as_bytes()[dir.len()], b'/' | b'\\')
}

/// `dir` is `inner` or holds it; an empty `dir` is the root.
fn holds(dir: &str, inner: &str) -> bool {
    dir.is_empty() || same(dir, inner) || under(inner, dir)
}

/// The folders that hold home folders here, with their shared folders.
fn homes() -> Vec<(String, &'static [&'static str])> {
    #[cfg(target_os = "macos")]
    {
        vec![("/Users".into(), &["Shared"]), ("/var/root".into(), &[])]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        vec![("/home".into(), &[]), ("/root".into(), &[])]
    }
    #[cfg(windows)]
    {
        let dir = win::profiles_dir()
            .and_then(|p| p.to_str().map(str::to_owned))
            .unwrap_or_else(|| r"C:\Users".into());
        vec![(dir, &["Public", "Default"])]
    }
    #[cfg(not(any(unix, windows)))]
    {
        Vec::new()
    }
}

/// A Unix user's home folder. Blocking: it may ask a directory service.
#[cfg(unix)]
pub fn home_of_uid(uid: u32) -> Option<PathBuf> {
    nix::unistd::User::from_uid(nix::unistd::Uid::from_raw(uid))
        .ok()
        .flatten()
        .map(|u| u.dir)
}

/// `uid` (primary group `gid`) belongs to `group`. Blocking.
#[cfg(unix)]
pub fn in_group(uid: u32, gid: u32, group: &str) -> bool {
    use nix::unistd::{Group, Uid, User};
    let Ok(Some(group)) = Group::from_name(group) else {
        return false;
    };
    gid == group.gid.as_raw()
        || User::from_uid(Uid::from_raw(uid))
            .ok()
            .flatten()
            .is_some_and(|u| group.mem.contains(&u.name))
}

/// Whether `uid` is the account the daemon runs as.
#[cfg(unix)]
pub fn is_own_uid(uid: u32) -> bool {
    nix::unistd::geteuid().as_raw() == uid
}

#[cfg(windows)]
pub mod win {
    use std::path::PathBuf;

    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A string value under HKLM, with `%…%` expanded.
    fn registry_string(key: &str, value: &str) -> Option<String> {
        let (key, value) = (wide(key), wide(value));
        let mut bytes = 0u32;
        // SAFETY: both names are NUL-terminated; the first call asks only
        // for the size.
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key.as_ptr()),
                PCWSTR(value.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut bytes),
            )
        };
        if r != ERROR_SUCCESS || bytes == 0 {
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
        // SAFETY: `buf` holds `bytes` bytes.
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key.as_ptr()),
                PCWSTR(value.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if r != ERROR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16(&buf[..end]).ok()
    }

    /// The folder holding the user profiles ("C:\Users").
    pub fn profiles_dir() -> Option<PathBuf> {
        registry_string(PROFILE_LIST, "ProfilesDirectory").map(PathBuf::from)
    }

    /// The profile folder of the user with this SID.
    pub fn profile_of(sid: &str) -> Option<PathBuf> {
        registry_string(&format!(r"{PROFILE_LIST}\{sid}"), "ProfileImagePath").map(PathBuf::from)
    }

    /// The user SID of an access token, as "S-1-5-…".
    pub fn token_sid(token: HANDLE) -> Option<String> {
        let mut len = 0u32;
        // SAFETY: the first call asks only for the size.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut len) };
        if len == 0 {
            return None;
        }
        // u64 for TOKEN_USER's alignment.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: `buf` holds `len` bytes; the SID it points to is inside
        // `buf`, which lives until the string is made.
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                len,
                &mut len,
            )
            .ok()?;
            let user = &*buf.as_ptr().cast::<TOKEN_USER>();
            let mut text = PWSTR::null();
            ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
            let sid = text.to_string().ok();
            let _ = LocalFree(Some(HLOCAL(text.0.cast())));
            sid
        }
    }

    /// The SID of the account the daemon runs as.
    pub fn own_sid() -> Option<String> {
        let mut token = HANDLE::default();
        // SAFETY: the pseudo handle needs no closing; the token is closed
        // below.
        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
            let sid = token_sid(token);
            let _ = CloseHandle(token);
            sid
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNIX: &[(&str, &[&str])] = &[("/Users", &["Shared"]), ("/var/root", &[])];

    #[test]
    fn a_user_sees_their_own_home_and_the_shared_folder_only() {
        let h = Hidden::new(UNIX, Some("/Users/ann"));
        assert!(h.shows("/Users/ann"));
        assert!(h.shows("/Users/ann/notes.txt"));
        assert!(h.shows("/Users/Shared/x"));
        assert!(h.shows("/Users"));
        assert!(h.shows("/Applications/x.app"));
        assert!(!h.shows("/Users/bob"));
        assert!(!h.shows("/Users/bob/notes.txt"));
        assert!(
            !h.shows("/Users/annex/notes.txt"),
            "a prefix isn't a folder"
        );
        assert!(!h.shows("/var/root/.ssh"));
    }

    #[test]
    fn totals_are_shown_only_for_a_folder_holding_no_hidden_one() {
        let h = Hidden::new(UNIX, Some("/Users/ann"));
        assert!(h.shows_all_under("/Users/ann/projects"));
        assert!(h.shows_all_under("/Users/ann/"));
        assert!(h.shows_all_under("/Users/Shared"));
        assert!(h.shows_all_under("/Applications"));
        assert!(!h.shows_all_under("/Users"));
        assert!(!h.shows_all_under("/"));
        assert!(!h.shows_all_under("/var"));
        assert!(!h.shows_all_under("/Users/bob"));
        assert!(Hidden::none().shows_all_under("/"));
    }

    #[test]
    fn an_unknown_user_sees_no_home_and_none_hides_nothing() {
        let h = Hidden::new(UNIX, None);
        assert!(!h.shows("/Users/ann/x"));
        assert!(h.shows("/Users/Shared/x"));
        assert!(Hidden::none().shows("/Users/bob/x"));
        assert!(Hidden::none().conditions().is_empty());
    }

    #[test]
    fn windows_profiles_ignore_case_and_use_backslashes() {
        let h = Hidden::new(&[(r"C:\Users", &["Public"])], Some(r"C:\Users\Ann"));
        assert!(h.shows(r"c:\users\ann\Desktop\a.txt"));
        assert!(h.shows(r"C:\Users\Public\x"));
        assert!(!h.shows(r"C:\Users\Bob\Desktop\a.txt"));
        assert!(h.shows(r"D:\Users\Bob\a.txt"));
    }

    #[test]
    fn notices_name_only_the_folders_shown() {
        use fs_protocol::ipc_protocol::{Notice, NOTICE_FOLDERS};
        let h = Hidden::new(UNIX, Some("/Users/ann"));
        let applied = |folders: &[&str]| Notice::Applied {
            events: 3,
            folders: folders.iter().map(|f| f.to_string()).collect(),
        };
        let got = notice_for(applied(&["/Users/ann/x", "/Users/bob/y"]), &h);
        assert_eq!(
            format!("{got:?}"),
            format!("{:?}", Some(applied(&["/Users/ann/x"])))
        );
        assert!(notice_for(applied(&["/Users/bob/y"]), &h).is_none());
        let many: Vec<String> = (0..NOTICE_FOLDERS)
            .map(|i| format!("/Users/bob/{i}"))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            format!("{:?}", notice_for(applied(&many), &h)),
            format!("{:?}", Some(applied(&[])))
        );
        let bob = applied(&["/Users/bob/y"]);
        assert!(notice_for(bob, &Hidden::none()).is_some());
    }

    fn check_store(store: &crate::store::FileStore) {
        use crate::store::FileRecord;
        let paths = [
            "/Users/ann",
            "/Users/ann/a.txt",
            "/Users/bob",
            "/Users/bob/b.txt",
            "/Users/Shared/s.txt",
            "/var/root/r.txt",
            "/opt/o.txt",
        ];
        for p in paths {
            let is_dir = !p.ends_with(".txt");
            store
                .upsert_file(&FileRecord {
                    id: None,
                    path: p.into(),
                    name: p.rsplit('/').next().unwrap_or(p).into(),
                    extension: (!is_dir).then(|| "txt".into()),
                    size_bytes: 1,
                    mtime: 0,
                    ctime: 0,
                    is_dir,
                    is_hidden: false,
                    is_symlink: false,
                    attrib_bitmask: 0,
                    content_indexed: false,
                    tantivy_id: None,
                    indexed_at: 0,
                    archive_path: None,
                })
                .unwrap();
        }
        let h = Hidden::new(UNIX, Some("/Users/ann"));
        let mut got: Vec<String> = store
            .search_conditions(&h.conditions(), 100)
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        got.sort();
        let mut want: Vec<&str> = paths.into_iter().filter(|p| h.shows(p)).collect();
        want.sort();
        assert_eq!(got, want);
        assert_eq!(
            want,
            [
                "/Users/Shared/s.txt",
                "/Users/ann",
                "/Users/ann/a.txt",
                "/opt/o.txt"
            ]
        );
    }

    #[test]
    fn the_conditions_hide_the_rows_in_the_store() {
        check_store(&crate::store::FileStore::empty());
    }
}
