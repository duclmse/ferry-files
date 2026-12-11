//! Passwords saved for connections, kept in the system's keychain (Keychain on macOS, Credential
//! Manager on Windows, the Secret Service on Linux) under the connection's id, or, when Settings
//! says so, in Ferry's own file (`ferry.secrets.json` in its data, only its owner may read it),
//! for a computer whose keychain asks each time or isn't there. The UI sends a password only to
//! save it; nothing gives one back to it.
//!
//! What's in Ferry's file is looked up first, so one moved there needs nothing of the keychain.
//! Saved in the keychain, a password leaves the file, so the file never hides a newer one.
//!
//! `ssh` gets a password from an askpass program: the app runs itself with `ASKPASS_ENV` set to
//! the connection's id, and `askpass` prints the saved password and exits. So the password is
//! never in a command line or the environment.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const SERVICE: &str = "Ferry Files";
/// Set (to a connection's id) when the app is started as `ssh`'s askpass program.
const ASKPASS_ENV: &str = "FERRY_FILES_ASKPASS";
/// Set beside it when passwords are kept in Ferry's file, so askpass leaves the keychain be.
const IN_FERRY_ENV: &str = "FERRY_FILES_SECRETS_IN_FERRY";

/// Passwords are kept in Ferry's file, not the keychain.
static IN_FERRY: AtomicBool = AtomicBool::new(false);
/// Held while the file is read and written, so two saves don't lose one.
static FILE_LOCK: Mutex<()> = Mutex::new(());

/// Where passwords are kept from now on: Ferry's file (`true`) or the keychain.
pub fn keep_in_ferry(on: bool) {
    IN_FERRY.store(on, Ordering::Relaxed);
}

fn in_ferry() -> bool {
    IN_FERRY.load(Ordering::Relaxed)
}

/// Ferry's own file of passwords.
pub fn file() -> PathBuf {
    #[cfg(test)]
    if let Some(at) = tests::FILE.get() {
        return at.clone();
    }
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

pub fn entry(id: &str) -> std::result::Result<keyring::Entry, String> {
    check_id(id)?;
    keyring::Entry::new(SERVICE, id).map_err(|e| format!("Can't use the keychain: {e}"))
}

/// The password saved for connection `id`, if there is one: Ferry's file's, else (unless
/// passwords are kept in Ferry) the keychain's.
pub fn get(id: &str) -> Option<String> {
    check_id(id).ok()?;
    if let Some(p) = read_file().remove(id) {
        return Some(p);
    }
    if in_ferry() {
        return None;
    }
    entry(id).ok()?.get_password().ok()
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
        (
            IN_FERRY_ENV.into(),
            if in_ferry() { "1" } else { "" }.into(),
        ),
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
    keep_in_ferry(std::env::var(IN_FERRY_ENV).is_ok_and(|v| v == "1"));
    let prompt = std::env::args().nth(1).unwrap_or_default().to_lowercase();
    if prompt.contains("password") || prompt.contains("passphrase") {
        if let Some(p) = get(&id) {
            println!("{p}");
            std::process::exit(0);
        }
    }
    std::process::exit(1);
}

/// Saves `secret` as connection `id`'s password, replacing one saved before, where passwords
/// are kept now.
pub fn set(id: &str, secret: &str) -> Result<(), String> {
    check_id(id)?;
    if in_ferry() {
        return change_file(|all| {
            all.insert(id.to_string(), secret.to_string());
            true
        });
    }
    set_in_keychain(id, secret)?;
    change_file(|all| all.remove(id).is_some())
}

fn set_in_keychain(id: &str, secret: &str) -> Result<(), String> {
    entry(id)?
        .set_password(secret)
        .map_err(|e| format!("Couldn't save the password in the keychain: {e}"))
}

/// Forgets connection `id`'s password; fine when there was none. Kept in Ferry, the keychain
/// isn't asked: what's there was moved out when that was chosen.
pub fn clear(id: &str) -> Result<(), String> {
    check_id(id)?;
    change_file(|all| all.remove(id).is_some())?;
    if in_ferry() {
        return Ok(());
    }
    clear_in_keychain(id)
}

fn clear_in_keychain(id: &str) -> Result<(), String> {
    match entry(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!(
            "Couldn't remove the password from the keychain: {e}"
        )),
    }
}

/// Moves the passwords of connections `ids` to where passwords are kept now (`keep_in_ferry`):
/// from the keychain into Ferry's file, or back. How many moved, and the first problem met; a
/// connection with no password saved is passed over.
pub fn move_all(ids: &[String]) -> (usize, Option<String>) {
    let mut moved = 0;
    let mut problem = None;
    for id in ids {
        if check_id(id).is_err() {
            continue;
        }
        let done = if in_ferry() {
            match entry(id).ok().and_then(|e| e.get_password().ok()) {
                Some(p) => change_file(|all| {
                    all.insert(id.clone(), p);
                    true
                })
                .and_then(|()| clear_in_keychain(id))
                .map(|()| true),
                None => Ok(false),
            }
        } else {
            match read_file().remove(id) {
                Some(p) => set_in_keychain(id, &p)
                    .and_then(|()| change_file(|all| all.remove(id).is_some()))
                    .map(|()| true),
                None => Ok(false),
            }
        };
        match done {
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
    pub(super) static FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

    #[test]
    fn passwords_kept_in_ferry_are_saved_found_and_forgotten_in_its_file() {
        let dir = tempfile::tempdir().unwrap();
        FILE.set(dir.path().join("ferry.secrets.json")).unwrap();
        keep_in_ferry(true);
        set("conn-a", "pw1").unwrap();
        set("conn-b", "pw2").unwrap();
        assert_eq!(get("conn-a").as_deref(), Some("pw1"));
        set("conn-a", "pw3").unwrap();
        assert_eq!(get("conn-a").as_deref(), Some("pw3"));
        clear("conn-a").unwrap();
        assert_eq!(get("conn-a"), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(file()).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "others can't read it");
        }
        clear("conn-b").unwrap();
        assert!(!file().exists(), "an empty file goes");
        assert!(set("", "x").is_err());
    }
}
