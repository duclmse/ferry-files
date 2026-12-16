//! Passwords saved for connections, each where its connection says (`Place`): in the system's
//! keychain (Keychain on macOS, Credential Manager on Windows, the Secret Service on Linux) under
//! the connection's id, or in Ferry's own file (`ferry.secrets.json` in its data, only its owner
//! may read it), for a computer whose keychain asks each time or isn't there. The UI sends a
//! password only to save it; it gets one back only from Ferry's file (`reveal`), which isn't
//! encrypted anyway.
//!
//! A password is in one place: saved in the other, it leaves the first. Ferry's file is looked
//! up first, so one kept there needs nothing of the keychain, and is what says which place it is.
//!
//! `ssh` gets a password from an askpass program: the app runs itself with `ASKPASS_ENV` set to
//! the connection's id, and `askpass` prints the saved password and exits. So the password is
//! never in a command line or the environment.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

#[cfg(not(test))]
const SERVICE: &str = "Ferry Files";
/// Set (to a connection's id) when the app is started as `ssh`'s askpass program.
const ASKPASS_ENV: &str = "FERRY_FILES_ASKPASS";

/// Where a password is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The system's keychain.
    Keychain,
    /// Ferry's own file, which isn't encrypted.
    Ferry,
}

/// Held while the file is read and written, so two saves don't lose one.
static FILE_LOCK: Mutex<()> = Mutex::new(());

/// Ferry's own file of passwords.
pub fn file() -> PathBuf {
    #[cfg(test)]
    return tests::file();
    #[cfg(not(test))]
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("ferry.secrets.json")
}

fn read_file() -> BTreeMap<String, String> {
    std::fs::read(file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Writes the passwords whole, readable by the owner alone, through a file beside it so a crash
/// leaves the old one.
fn write_file(all: &BTreeMap<String, String>) -> Result<(), String> {
    let at = file();
    if let Some(dir) = at.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't make Ferry's folder: {e}"))?;
    }
    if all.is_empty() {
        return match std::fs::remove_file(&at) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("Couldn't remove Ferry's passwords file: {e}"))
            }
            _ => Ok(()),
        };
    }
    let body = serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?;
    let tmp = at.with_extension("json.new");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let done = o.open(&tmp).and_then(|mut f| {
        use std::io::Write;
        f.write_all(&body)?;
        f.sync_all()
    });
    done.and_then(|()| std::fs::rename(&tmp, &at))
        .map_err(|e| format!("Couldn't save the password in Ferry's file: {e}"))
}

/// Changes the file's passwords with `f`, when it changed them (it says so).
fn change_file(f: impl FnOnce(&mut BTreeMap<String, String>) -> bool) -> Result<(), String> {
    let _held = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read_file();
    if f(&mut all) {
        write_file(&all)
    } else {
        Ok(())
    }
}

fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 100 {
        return Err("That isn't a connection's id.".into());
    }
    Ok(())
}

/// The system's keychain.
#[cfg(not(test))]
mod keychain {
    use super::SERVICE;

    fn entry(id: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, id).map_err(|e| format!("Can't use the keychain: {e}"))
    }

    /// None when there's none for `id`.
    pub fn get(id: &str) -> Result<Option<String>, String> {
        match entry(id)?.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("Couldn't read the password in the keychain: {e}")),
        }
    }

    pub fn set(id: &str, secret: &str) -> Result<(), String> {
        entry(id)?
            .set_password(secret)
            .map_err(|e| format!("Couldn't save the password in the keychain: {e}"))
    }

    /// Fine when there was none.
    pub fn clear(id: &str) -> Result<(), String> {
        match entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!(
                "Couldn't remove the password from the keychain: {e}"
            )),
        }
    }
}
#[cfg(test)]
use tests::keychain;

/// The password saved for connection `id`, if there is one: Ferry's file's, else the keychain's.
pub fn get(id: &str) -> Option<String> {
    check_id(id).ok()?;
    match reveal(id) {
        Some(p) => Some(p),
        None => keychain::get(id).ok().flatten(),
    }
}

/// Connection `id`'s password when it's kept in Ferry's file, to show: one in the keychain
/// stays there.
pub fn reveal(id: &str) -> Option<String> {
    read_file().remove(id)
}

/// Where connection `id`'s password is, when one is saved. The keychain isn't asked, as it may
/// ask the user.
pub fn place(id: &str) -> Place {
    if read_file().contains_key(id) {
        Place::Ferry
    } else {
        Place::Keychain
    }
}

/// What `ssh` needs in its environment to ask the app for connection `id`'s password.
pub fn askpass_env(id: &str) -> Vec<(String, String)> {
    let me = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    vec![
        ("SSH_ASKPASS".into(), me),
        // OpenSSH 8.4 and later: use it even with a terminal.
        ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
        // Older ssh uses askpass only when there's a display.
        (
            "DISPLAY".into(),
            std::env::var("DISPLAY").unwrap_or_else(|_| ":0".into()),
        ),
        (ASKPASS_ENV.into(), id.into()),
    ]
}

/// Sets up `ssh` to get connection `id`'s password from the app.
pub fn ssh_asks(c: &mut Command, id: &str) {
    c.envs(askpass_env(id));
}

/// When the app was started as `ssh`'s askpass program: answers and exits. Only password and
/// passphrase prompts get the password; anything else (like a new host key) is refused.
pub fn askpass() {
    let Ok(id) = std::env::var(ASKPASS_ENV) else {
        return;
    };
    let prompt = std::env::args().nth(1).unwrap_or_default().to_lowercase();
    if prompt.contains("password") || prompt.contains("passphrase") {
        if let Some(p) = get(&id) {
            println!("{p}");
            std::process::exit(0);
        }
    }
    std::process::exit(1);
}

/// Saves `secret` as connection `id`'s password in `to`, replacing one saved before, wherever
/// that is.
pub fn set(id: &str, secret: &str, to: Place) -> Result<(), String> {
    check_id(id)?;
    match to {
        Place::Ferry => {
            change_file(|all| {
                all.insert(id.to_string(), secret.to_string());
                true
            })?;
            // Saved, whether or not this computer has a keychain to take an older one out of.
            let _ = keychain::clear(id);
            Ok(())
        }
        Place::Keychain => {
            keychain::set(id, secret)?;
            change_file(|all| all.remove(id).is_some())
        }
    }
}

/// Forgets connection `id`'s password, wherever it is; fine when there was none.
pub fn clear(id: &str) -> Result<(), String> {
    check_id(id)?;
    let mut was = false;
    change_file(|all| {
        was = all.remove(id).is_some();
        was
    })?;
    match keychain::clear(id) {
        // It was in the file: this computer may have no keychain.
        Err(_) if was => Ok(()),
        r => r,
    }
}

/// Moves connection `id`'s password to `to`. False when it's there already, or none is saved.
pub fn move_to(id: &str, to: Place) -> Result<bool, String> {
    check_id(id)?;
    if place(id) == to {
        return Ok(false);
    }
    let Some(p) = (match to {
        Place::Ferry => keychain::get(id)?,
        Place::Keychain => reveal(id),
    }) else {
        return Ok(false);
    };
    set(id, &p, to)?;
    Ok(true)
}

/// Moves the passwords of connections `ids` to `to`. How many moved, and the first problem met; a
/// connection with no password saved is passed over.
pub fn move_all(ids: &[String], to: Place) -> (usize, Option<String>) {
    let mut moved = 0;
    let mut problem = None;
    for id in ids {
        match move_to(id, to) {
            Ok(true) => moved += 1,
            Ok(false) => {}
            Err(e) => {
                problem.get_or_insert(e);
            }
        }
    }
    (moved, problem)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file the tests use, in place of Ferry's.
    pub(super) fn file() -> PathBuf {
        static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        DIR.get_or_init(|| tempfile::tempdir().unwrap())
            .path()
            .join("ferry.secrets.json")
    }

    /// The tests' keychain, in place of the computer's. Ids starting "broken" can't be used.
    pub(super) mod keychain {
        use super::*;
        static KEPT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

        fn kept(
            id: &str,
        ) -> Result<std::sync::MutexGuard<'static, BTreeMap<String, String>>, String> {
            if id.starts_with("broken") {
                return Err("no keychain".into());
            }
            Ok(KEPT.lock().unwrap_or_else(|e| e.into_inner()))
        }
        pub fn get(id: &str) -> Result<Option<String>, String> {
            Ok(kept(id)?.get(id).cloned())
        }
        pub fn set(id: &str, secret: &str) -> Result<(), String> {
            kept(id)?.insert(id.into(), secret.into());
            Ok(())
        }
        pub fn clear(id: &str) -> Result<(), String> {
            kept(id)?.remove(id);
            Ok(())
        }
    }

    #[test]
    fn each_password_is_kept_where_its_connection_says() {
        let in_keychain = |id: &str| keychain::get(id).unwrap();
        set("conn-a", "pw1", Place::Ferry).unwrap();
        set("conn-b", "pw2", Place::Keychain).unwrap();
        assert_eq!(get("conn-a").as_deref(), Some("pw1"));
        assert_eq!(get("conn-b").as_deref(), Some("pw2"));
        assert_eq!(place("conn-a"), Place::Ferry);
        assert_eq!(place("conn-b"), Place::Keychain);
        // Only the file's is given back to be shown.
        assert_eq!(reveal("conn-a").as_deref(), Some("pw1"));
        assert_eq!(reveal("conn-b"), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(file()).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "others can't read it");
        }
        // Moved, it isn't left behind; moved again, there's nothing to do.
        assert_eq!(move_to("conn-a", Place::Keychain), Ok(true));
        assert_eq!(move_to("conn-a", Place::Keychain), Ok(false));
        assert_eq!(
            (reveal("conn-a"), in_keychain("conn-a").as_deref()),
            (None, Some("pw1"))
        );
        assert_eq!(move_to("conn-a", Place::Ferry), Ok(true));
        assert_eq!(in_keychain("conn-a"), None);
        // A new one saved in the other place replaces the old one.
        set("conn-a", "pw3", Place::Keychain).unwrap();
        assert_eq!(
            (reveal("conn-a"), get("conn-a").as_deref()),
            (None, Some("pw3"))
        );
        let ids = ["conn-a", "conn-b", "conn-none"].map(String::from);
        assert_eq!(move_all(&ids, Place::Ferry), (2, None));
        // No keychain on this computer: the file works without it, and a failed move keeps it.
        set("broken", "pw4", Place::Ferry).unwrap();
        assert!(move_to("broken", Place::Keychain).is_err());
        assert_eq!(get("broken").as_deref(), Some("pw4"));
        for id in ["conn-a", "conn-b", "broken"] {
            clear(id).unwrap();
            assert_eq!(get(id), None);
        }
        assert!(!file().exists(), "an empty file goes");
        assert!(set("", "x", Place::Ferry).is_err());
    }
}
