//! Signing in to REST and gRPC with an account of the computer
//! (`api.os_login`): the password is checked by PAM on Linux and macOS and by
//! `LogonUserW` on Windows, as a login would be.
//!
//! A check can take seconds (PAM waits after a wrong password, and a domain
//! account may ask a domain controller), so it blocks: callers run it off
//! the runtime's threads. A successful sign-in is remembered for a few
//! minutes, keyed by a digest of the name and password made with a key only
//! this process knows, so a client sending Basic credentials on every
//! request doesn't pay for the check each time. Wrong passwords aren't
//! remembered.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// How long a sign-in is trusted before the password is checked again; a
/// changed password or a removed administrator right counts after this.
const REMEMBER: Duration = Duration::from_secs(5 * 60);
/// Sign-ins remembered at once.
const REMEMBERED: usize = 256;
/// Checks running at once. Each holds a blocking thread for as long as the
/// system takes, and wrong passwords are slow on purpose, so more are refused
/// rather than queued.
const CHECKS: usize = 8;

/// A user whose password was accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub name: String,
    /// root or a member of `api.admin_group` on Unix; a member of
    /// Administrators on Windows.
    pub admin: bool,
    /// Their home folder, when the system names one.
    pub home: Option<PathBuf>,
    /// The account fsd itself runs as.
    pub own: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoginError {
    /// Wrong name or password, or the account may not sign in now.
    Refused,
    /// Too many checks are running.
    Busy,
    /// The system's sign-in can't be used: PAM missing, say.
    Unavailable(String),
}

/// What a check needs from the config.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub pam_service: String,
    pub admin_group: Option<String>,
}

/// Sign-ins by the keyed digest of their credentials, with when they were made.
type Remembered = HashMap<[u8; 32], (Instant, Arc<Login>)>;

pub struct Logins {
    key: [u8; 32],
    remembered: Mutex<Remembered>,
    running: AtomicUsize,
}

/// The daemon's sign-ins, shared by REST and gRPC.
pub static LOGINS: LazyLock<Logins> = LazyLock::new(Logins::new);

impl Logins {
    fn new() -> Self {
        let mut key = [0u8; 32];
        key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        Self {
            key,
            remembered: Mutex::new(HashMap::new()),
            running: AtomicUsize::new(0),
        }
    }

    fn digest(&self, user: &str, password: &str, settings: &Settings) -> [u8; 32] {
        let mut h = blake3::Hasher::new_keyed(&self.key);
        // Lengths first, so no two inputs run together the same way.
        for part in [
            user,
            password,
            &settings.pam_service,
            settings.admin_group.as_deref().unwrap_or(""),
        ] {
            h.update(&(part.len() as u64).to_le_bytes());
            h.update(part.as_bytes());
        }
        *h.finalize().as_bytes()
    }

    /// A sign-in remembered from the last few minutes. Doesn't block.
    pub fn remembered(
        &self,
        user: &str,
        password: &str,
        settings: &Settings,
    ) -> Option<Arc<Login>> {
        let key = self.digest(user, password, settings);
        let mut map = self.remembered.lock().ok()?;
        match map.get(&key) {
            Some((at, login)) if at.elapsed() < REMEMBER => Some(Arc::clone(login)),
            Some(_) => {
                map.remove(&key);
                None
            }
            None => None,
        }
    }

    fn remember(&self, key: [u8; 32], login: &Arc<Login>) {
        let Ok(mut map) = self.remembered.lock() else {
            return;
        };
        if map.len() >= REMEMBERED {
            map.retain(|_, (at, _)| at.elapsed() < REMEMBER);
        }
        if map.len() >= REMEMBERED {
            // Still full of live ones: drop the oldest.
            if let Some(oldest) = map.iter().min_by_key(|(_, (at, _))| *at).map(|(k, _)| *k) {
                map.remove(&oldest);
            }
        }
        map.insert(key, (Instant::now(), Arc::clone(login)));
    }

    /// Lets other modules' tests sign in without the system's accounts.
    #[cfg(test)]
    pub fn remember_for_test(&self, user: &str, password: &str, settings: &Settings, login: Login) {
        self.remember(self.digest(user, password, settings), &Arc::new(login));
    }

    /// Checks the password with the system. Blocking.
    pub fn verify(
        &self,
        user: &str,
        password: &str,
        settings: &Settings,
    ) -> Result<Arc<Login>, LoginError> {
        if let Some(login) = self.remembered(user, password, settings) {
            return Ok(login);
        }
        self.run_check(user, password, settings, imp::verify)
    }

    fn run_check(
        &self,
        user: &str,
        password: &str,
        settings: &Settings,
        check: impl FnOnce(&str, &str, &Settings) -> Result<Login, LoginError>,
    ) -> Result<Arc<Login>, LoginError> {
        if user.is_empty() || password.is_empty() || user.contains('\0') || password.contains('\0')
        {
            return Err(LoginError::Refused);
        }
        if self.running.fetch_add(1, Ordering::AcqRel) >= CHECKS {
            self.running.fetch_sub(1, Ordering::AcqRel);
            return Err(LoginError::Busy);
        }
        let result = check(user, password, settings);
        self.running.fetch_sub(1, Ordering::AcqRel);
        let login = Arc::new(result?);
        self.remember(self.digest(user, password, settings), &login);
        Ok(login)
    }
}

#[cfg(unix)]
mod imp {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::sync::OnceLock;

    use super::{Login, LoginError, Settings};

    const PAM_SUCCESS: c_int = 0;
    const PAM_CONV_ERR: c_int = 19;
    const PAM_PROMPT_ECHO_OFF: c_int = 1;
    const PAM_PROMPT_ECHO_ON: c_int = 2;
    // The same bit in Linux-PAM and OpenPAM (macOS); PAM_SILENT differs, so
    // it isn't used.
    const PAM_DISALLOW_NULL_AUTHTOK: c_int = 1;

    #[repr(C)]
    struct PamMessage {
        msg_style: c_int,
        msg: *const c_char,
    }

    #[repr(C)]
    struct PamResponse {
        resp: *mut c_char,
        resp_retcode: c_int,
    }

    type Conv = unsafe extern "C" fn(
        c_int,
        *mut *const PamMessage,
        *mut *mut PamResponse,
        *mut c_void,
    ) -> c_int;

    #[repr(C)]
    struct PamConv {
        conv: Conv,
        appdata_ptr: *mut c_void,
    }

    type Start = unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        *const PamConv,
        *mut *mut c_void,
    ) -> c_int;
    type Step = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

    struct Pam {
        start: Start,
        authenticate: Step,
        acct_mgmt: Step,
        end: Step,
        // Keeps the functions above loaded.
        _lib: libloading::Library,
    }

    #[cfg(target_os = "macos")]
    const LIBS: &[&str] = &["/usr/lib/libpam.2.dylib", "libpam.dylib"];
    #[cfg(not(target_os = "macos"))]
    const LIBS: &[&str] = &["libpam.so.0", "libpam.so"];

    fn pam() -> Result<&'static Pam, LoginError> {
        static PAM: OnceLock<Result<Pam, String>> = OnceLock::new();
        PAM.get_or_init(|| {
            let mut last = String::new();
            for &name in LIBS {
                // SAFETY: libpam runs no code of ours when loaded, and the
                // signatures are those in <security/pam_appl.h>.
                match unsafe { libloading::Library::new(name) } {
                    Ok(lib) => unsafe {
                        let start = *lib
                            .get::<Start>(b"pam_start\0")
                            .map_err(|e| e.to_string())?;
                        let authenticate = *lib
                            .get::<Step>(b"pam_authenticate\0")
                            .map_err(|e| e.to_string())?;
                        let acct_mgmt = *lib
                            .get::<Step>(b"pam_acct_mgmt\0")
                            .map_err(|e| e.to_string())?;
                        let end = *lib.get::<Step>(b"pam_end\0").map_err(|e| e.to_string())?;
                        return Ok(Pam {
                            start,
                            authenticate,
                            acct_mgmt,
                            end,
                            _lib: lib,
                        });
                    },
                    Err(e) => last = e.to_string(),
                }
            }
            Err(format!("PAM isn't installed ({last})"))
        })
        .as_ref()
        .map_err(|e| LoginError::Unavailable(e.clone()))
    }

    /// Answers PAM's prompts: the password to hidden ones, the user name to
    /// visible ones, nothing to messages. PAM frees the answers.
    unsafe extern "C" fn converse(
        count: c_int,
        messages: *mut *const PamMessage,
        out: *mut *mut PamResponse,
        data: *mut c_void,
    ) -> c_int {
        let Ok(n) = usize::try_from(count) else {
            return PAM_CONV_ERR;
        };
        if n == 0 || messages.is_null() || out.is_null() || data.is_null() {
            return PAM_CONV_ERR;
        }
        // SAFETY: `data` is the `Answers` that `verify` passed to pam_start,
        // alive for the whole conversation.
        let answers = unsafe { &*data.cast::<Answers>() };
        // SAFETY: calloc'd, as PAM frees it with free().
        let replies =
            unsafe { libc::calloc(n, std::mem::size_of::<PamResponse>()) }.cast::<PamResponse>();
        if replies.is_null() {
            return PAM_CONV_ERR;
        }
        for i in 0..n {
            // Linux-PAM and OpenPAM both pass an array of pointers to
            // messages (Solaris passed a pointer to an array; with one
            // message the two agree).
            // SAFETY: PAM passes `count` valid message pointers.
            let style = unsafe { (**messages.add(i)).msg_style };
            let text = match style {
                PAM_PROMPT_ECHO_OFF => Some(&answers.password),
                PAM_PROMPT_ECHO_ON => Some(&answers.user),
                _ => None,
            };
            if let Some(text) = text {
                // SAFETY: strdup'd, as PAM frees it with free().
                let copy = unsafe { libc::strdup(text.as_ptr()) };
                if copy.is_null() {
                    // SAFETY: frees what was handed out so far, then the array.
                    unsafe {
                        for j in 0..i {
                            libc::free((*replies.add(j)).resp.cast());
                        }
                        libc::free(replies.cast());
                    }
                    return PAM_CONV_ERR;
                }
                // SAFETY: `i < n`, inside the calloc'd array.
                unsafe { (*replies.add(i)).resp = copy };
            }
        }
        // SAFETY: `out` is PAM's to receive the array.
        unsafe { *out = replies };
        PAM_SUCCESS
    }

    struct Answers {
        user: CString,
        password: CString,
    }

    pub(super) fn verify(
        user: &str,
        password: &str,
        settings: &Settings,
    ) -> Result<Login, LoginError> {
        let pam = pam()?;
        let (Ok(c_user), Ok(c_password), Ok(service)) = (
            CString::new(user),
            CString::new(password),
            CString::new(settings.pam_service.as_str()),
        ) else {
            return Err(LoginError::Refused);
        };
        let mut answers = Answers {
            user: c_user.clone(),
            password: c_password,
        };
        let conv = PamConv {
            conv: converse,
            appdata_ptr: (&mut answers as *mut Answers).cast(),
        };
        let mut handle: *mut c_void = std::ptr::null_mut();
        // SAFETY: the strings, `conv` and `answers` outlive the handle, which
        // pam_end closes on every path.
        let status = unsafe {
            let started = (pam.start)(service.as_ptr(), c_user.as_ptr(), &conv, &mut handle);
            if started != PAM_SUCCESS || handle.is_null() {
                return Err(LoginError::Unavailable(format!(
                    "PAM service {:?} couldn't start (error {started})",
                    settings.pam_service
                )));
            }
            let mut status = (pam.authenticate)(handle, PAM_DISALLOW_NULL_AUTHTOK);
            if status == PAM_SUCCESS {
                // An expired or locked account is refused as a login would be.
                status = (pam.acct_mgmt)(handle, PAM_DISALLOW_NULL_AUTHTOK);
            }
            (pam.end)(handle, status);
            status
        };
        // The password copy is no longer needed; clear it before it's freed.
        let mut bytes = std::mem::take(&mut answers.password).into_bytes();
        bytes.fill(0);
        if status != PAM_SUCCESS {
            return Err(LoginError::Refused);
        }
        let account = nix::unistd::User::from_name(user).ok().flatten();
        let Some(account) = account else {
            // PAM knew the account but the system's user list doesn't: no
            // home folder, no rights.
            return Ok(Login {
                name: user.to_owned(),
                admin: false,
                home: None,
                own: false,
            });
        };
        let uid = account.uid.as_raw();
        let admin = uid == 0
            || settings
                .admin_group
                .as_deref()
                .is_some_and(|g| crate::api::privacy::in_group(uid, account.gid.as_raw(), g));
        Ok(Login {
            name: user.to_owned(),
            admin,
            home: Some(account.dir),
            own: crate::api::privacy::is_own_uid(uid),
        })
    }
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        CreateWellKnownSid, EqualSid, GetTokenInformation, LOGON32_LOGON_NETWORK,
        LOGON32_PROVIDER_DEFAULT, LogonUserW, PSID, SECURITY_MAX_SID_SIZE, TOKEN_GROUPS,
        TokenGroups, WELL_KNOWN_SID_TYPE, WinBuiltinAdministratorsSid, WinBuiltinGuestsSid,
    };
    use windows::core::PCWSTR;

    use super::{Login, LoginError, Settings};
    use crate::api::privacy::win;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// "DOMAIN\user", "user@domain" (no domain then) or "user" (this
    /// computer's account).
    pub(super) fn split(user: &str) -> (Option<&str>, &str) {
        match user.split_once('\\') {
            Some((domain, name)) => (Some(domain), name),
            None if user.contains('@') => (None, user),
            None => (Some("."), user),
        }
    }

    pub(super) fn verify(user: &str, password: &str, _: &Settings) -> Result<Login, LoginError> {
        let (domain, name) = split(user);
        let w_name = wide(name);
        let w_domain = domain.map(wide);
        let mut w_password = wide(password);
        let mut token = HANDLE::default();
        // SAFETY: the strings are NUL-terminated and live through the call;
        // the token is closed below.
        let logged_on = unsafe {
            LogonUserW(
                PCWSTR(w_name.as_ptr()),
                w_domain
                    .as_ref()
                    .map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
                PCWSTR(w_password.as_ptr()),
                // A network logon checks the password without the right to
                // log on locally and loads no profile.
                LOGON32_LOGON_NETWORK,
                LOGON32_PROVIDER_DEFAULT,
                &mut token,
            )
        };
        w_password.fill(0);
        if logged_on.is_err() {
            return Err(LoginError::Refused);
        }
        let sid = win::token_sid(token);
        // Windows signs a name it doesn't know in as Guest, whatever the password, where that
        // account is on: no password was checked. Its SID ends in 501 on every computer.
        let guest = in_group(token, WinBuiltinGuestsSid)
            || sid.as_deref().is_none_or(|s| s.ends_with("-501"));
        // Deny-only groups count too: Windows filters a local administrator's network logon to
        // deny-only (remote UAC), but the password is still an administrator's.
        let admin = in_group(token, WinBuiltinAdministratorsSid);
        // SAFETY: LogonUserW opened it.
        let _ = unsafe { CloseHandle(token) };
        if guest {
            return Err(LoginError::Refused);
        }
        let own = sid.is_some() && sid == win::own_sid();
        Ok(Login {
            name: user.to_owned(),
            admin,
            home: sid.as_deref().and_then(win::profile_of),
            own,
        })
    }

    /// Whether the token's groups, deny-only ones included, have `group`.
    fn in_group(token: HANDLE, group: WELL_KNOWN_SID_TYPE) -> bool {
        let mut wanted = [0u8; SECURITY_MAX_SID_SIZE as usize];
        let mut size = wanted.len() as u32;
        let wanted = PSID(wanted.as_mut_ptr().cast());
        // SAFETY: `wanted` holds `size` bytes.
        if unsafe { CreateWellKnownSid(group, None, Some(wanted), &mut size) }.is_err() {
            return false;
        }
        let mut len = 0u32;
        // SAFETY: the first call asks only for the size.
        let _ = unsafe { GetTokenInformation(token, TokenGroups, None, 0, &mut len) };
        if len == 0 {
            return false;
        }
        // u64 for TOKEN_GROUPS's alignment.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: `buf` holds `len` bytes; the group SIDs point inside it.
        unsafe {
            if GetTokenInformation(
                token,
                TokenGroups,
                Some(buf.as_mut_ptr().cast()),
                len,
                &mut len,
            )
            .is_err()
            {
                return false;
            }
            let groups = &*buf.as_ptr().cast::<TOKEN_GROUPS>();
            let all =
                std::slice::from_raw_parts(groups.Groups.as_ptr(), groups.GroupCount as usize);
            all.iter().any(|g| EqualSid(g.Sid, wanted).is_ok())
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::{Login, LoginError, Settings};

    pub(super) fn verify(_: &str, _: &str, _: &Settings) -> Result<Login, LoginError> {
        Err(LoginError::Unavailable(
            "signing in with the computer's accounts isn't supported here".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ann() -> Login {
        Login {
            name: "ann".into(),
            admin: false,
            home: Some("/home/ann".into()),
            own: false,
        }
    }

    #[test]
    fn a_sign_in_is_remembered_but_a_wrong_password_is_not() {
        let logins = Logins::new();
        let s = Settings::default();
        let mut checks = 0;
        let ok = logins.run_check("ann", "pw", &s, |_, _, _| {
            checks += 1;
            Ok(ann())
        });
        assert_eq!(ok.as_deref(), Ok(&ann()));
        assert_eq!(logins.remembered("ann", "pw", &s).as_deref(), Some(&ann()));
        assert_eq!(logins.remembered("ann", "other", &s), None);
        assert_eq!(logins.remembered("an", "npw", &s), None);
        let other = Settings {
            admin_group: Some("wheel".into()),
            ..Settings::default()
        };
        assert_eq!(logins.remembered("ann", "pw", &other), None);

        let refused = logins.run_check("ann", "bad", &s, |_, _, _| Err(LoginError::Refused));
        assert_eq!(refused, Err(LoginError::Refused));
        assert_eq!(logins.remembered("ann", "bad", &s), None);
        assert_eq!(checks, 1);
    }

    #[test]
    fn empty_names_and_passwords_never_reach_the_system() {
        let logins = Logins::new();
        let s = Settings::default();
        for (u, p) in [("", "pw"), ("ann", ""), ("a\0b", "pw"), ("ann", "p\0w")] {
            let r = logins.run_check(u, p, &s, |_, _, _| panic!("checked {u:?}"));
            assert_eq!(r, Err(LoginError::Refused));
        }
    }

    #[test]
    fn too_many_checks_at_once_are_refused() {
        let logins = Logins::new();
        logins.running.store(CHECKS, Ordering::Release);
        let r = logins.run_check("ann", "pw", &Settings::default(), |_, _, _| Ok(ann()));
        assert_eq!(r, Err(LoginError::Busy));
        assert_eq!(logins.running.load(Ordering::Acquire), CHECKS);
    }

    #[test]
    fn remembered_sign_ins_stay_bounded() {
        let logins = Logins::new();
        let s = Settings::default();
        for i in 0..=REMEMBERED {
            let user = format!("u{i}");
            assert!(
                logins
                    .run_check(&user, "pw", &s, |_, _, _| Ok(ann()))
                    .is_ok()
            );
        }
        assert_eq!(
            logins.remembered.lock().map(|m| m.len()).ok(),
            Some(REMEMBERED)
        );
        assert!(
            logins
                .remembered(&format!("u{REMEMBERED}"), "pw", &s)
                .is_some()
        );
    }

    // Asks the system's PAM, so it isn't run by default: `cargo test -p
    // fs-daemon os_login -- --ignored`.
    #[cfg(unix)]
    #[test]
    #[ignore]
    fn pam_refuses_an_unknown_account() {
        let s = Settings {
            pam_service: "login".into(),
            admin_group: None,
        };
        assert_eq!(
            imp::verify("fs-no-such-user-here", "not-a-password", &s),
            Err(LoginError::Refused)
        );
    }

    /// Where the Guest account is on, Windows itself signs such a name in.
    #[cfg(windows)]
    #[test]
    fn windows_refuses_a_name_nobody_has() {
        let settings = Settings {
            pam_service: String::new(),
            admin_group: None,
        };
        for user in ["fsd-test-nobody", "Guest"] {
            let login = imp::verify(user, "", &settings);
            assert!(matches!(login, Err(LoginError::Refused)), "{user}");
            let login = imp::verify(user, "wrong", &settings);
            assert!(matches!(login, Err(LoginError::Refused)), "{user}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_split_into_domain_and_user() {
        assert_eq!(imp::split(r"CORP\ann"), (Some("CORP"), "ann"));
        assert_eq!(imp::split("ann@corp.example"), (None, "ann@corp.example"));
        assert_eq!(imp::split("ann"), (Some("."), "ann"));
    }
}
